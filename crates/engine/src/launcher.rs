//! Starting, resuming, cancelling, and finishing runs.

use std::{
    collections::HashMap,
    future::{Future, poll_fn},
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
};

use crate::{
    context::{RunFrame, Services},
    events::RunChannel,
    executor::{self, Acquire, RunJob, RunSpec},
    graph::Plan,
    suspend::{self, PendingStart, StartMode},
};
use ironpipe_core::{
    Clock, CredentialResolver, EngineError, Item, NodeGroup, NodeRegistry, ResumeData, RunError,
    RunEvent, RunEventKind, RunHandle, RunId, RunLauncher, RunReporter, RunRequest, RunResult,
    RunStatus, ScriptEngine, StepStatus, SuspensionId, async_trait, broadcast,
    store::{ClaimKey, ClaimOutcome, NewRun, RunState, Store, StoreError, Suspension},
    validate,
};
use tokio::sync::Semaphore;

/// Channels kept for runs nobody listens to, before unused ones are dropped.
const CHANNEL_SWEEP_THRESHOLD: usize = 256;

/// Base URL of resume links until [`Engine::set_public_url`] sets another.
pub(crate) const DEFAULT_PUBLIC_URL: &str = "http://localhost:7878";

/// Largest run list page read at once by recovery.
pub(crate) const RECOVERY_PAGE: u32 = 500;

/// Settings of an [`Engine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineConfig {
    /// Runs that execute at once. Later runs wait, queued, in the order they started.
    pub max_concurrent_runs: usize,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            max_concurrent_runs: 20,
        }
    }
}

/// What the embedder gives the engine.
#[derive(Clone)]
pub struct EngineDeps {
    /// The source of time. Steps and the engine's timers do not use it for sleeping.
    pub clock: Arc<dyn Clock>,
    /// Every store the engine reads or writes.
    pub store: Arc<dyn Store>,
    /// Evaluates expressions and scripts.
    pub script: Arc<dyn ScriptEngine>,
    /// The available steps.
    pub registry: Arc<NodeRegistry>,
    /// Decrypts credentials for steps.
    pub credentials: Arc<dyn CredentialResolver>,
    /// The client steps get from `NodeContext::http`.
    pub http: reqwest::Client,
}

/// Executes workflow runs.
///
/// Cloning is cheap and every clone controls the same runs. It implements
/// [`RunLauncher`]. A run waits in the queue until a slot is free, holds a slot only
/// while it executes, and then reports its result through its [`RunHandle`].
///
/// A run whose steps all wait releases its slot and its in-memory state; its status
/// becomes `waiting` and a later [`RunLauncher::resume`] or [`Engine::recover`] builds
/// it again from the store. Call [`Engine::recover`] once at startup.
#[derive(Clone)]
pub struct Engine {
    pub(crate) inner: Arc<Inner>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine").finish_non_exhaustive()
    }
}

pub(crate) struct Inner {
    pub(crate) services: Arc<Services>,
    slots: Arc<Semaphore>,
    channels: Mutex<HashMap<RunId, Arc<RunChannel>>>,
    active: Mutex<HashMap<RunId, Arc<RunFrame>>>,
    /// Reporters of runs that are waiting, so their handle resolves when they end.
    reporters: Mutex<HashMap<RunId, RunReporter>>,
    /// Serializes the changes of a run between waiting, running, and cancelled.
    pub(crate) control: tokio::sync::Mutex<()>,
    shutting_down: AtomicBool,
    public_url: RwLock<String>,
}

impl Inner {
    /// The event channel of a run, created if needed. Lock order: `channels`, then
    /// nothing else.
    pub(crate) fn channel(&self, run_id: RunId, live: bool) -> Arc<RunChannel> {
        let mut channels = self.channels.lock().unwrap_or_else(PoisonError::into_inner);
        if channels.len() > CHANNEL_SWEEP_THRESHOLD {
            channels.retain(|_, channel| channel.in_use());
        }
        let channel = channels.entry(run_id).or_insert_with(|| {
            let channel = RunChannel::new(run_id);
            channel.set_live(live);
            Arc::new(channel)
        });
        if live {
            channel.set_live(true);
        }
        Arc::clone(channel)
    }

    pub(crate) fn active_frame(&self, run_id: RunId) -> Option<Arc<RunFrame>> {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&run_id)
            .cloned()
    }

    /// Drops the channel of a run that ended, so subscribers see the stream close after
    /// the events already sent. A run that only waits keeps its channel while someone
    /// listens.
    fn drop_channel(&self, run_id: RunId) {
        let mut channels = self.channels.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(channel) = channels.remove(&run_id) {
            channel.set_live(false);
        }
    }

    /// Whether the engine stopped accepting work.
    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    pub(crate) fn is_active(&self, run_id: RunId) -> bool {
        self.active_frame(run_id).is_some()
    }

    /// Base URL of resume links.
    pub(crate) fn public_url(&self) -> String {
        self.public_url
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Removes the frame of a run whose task ended. A frame that was already replaced
    /// by a newer activation of the same run leaves the newer one alone.
    fn detach(&self, frame: &Arc<RunFrame>) {
        let removed = {
            let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
            let is_current = active
                .get(&frame.run_id)
                .is_some_and(|current| Arc::ptr_eq(current, frame));
            if is_current {
                active.remove(&frame.run_id);
            }
            is_current
        };
        if !removed {
            return;
        }
        let mut channels = self.channels.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(channel) = channels.get(&frame.run_id) {
            channel.set_live(false);
            if !channel.in_use() {
                channels.remove(&frame.run_id);
            }
        }
    }

    fn take_reporter(&self, run_id: RunId) -> Option<RunReporter> {
        self.reporters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&run_id)
    }

    fn keep_reporter(&self, run_id: RunId, reporter: RunReporter) {
        self.reporters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(run_id, reporter);
    }

    /// Puts a frame in the active table. A frame that no longer takes resumes is
    /// replaced; one that still does is a conflict.
    fn insert_active(&self, frame: &Arc<RunFrame>) -> Result<(), EngineError> {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if active
            .get(&frame.run_id)
            .is_some_and(|current| current.takes_resumes())
        {
            return Err(EngineError::Conflict(
                "This run is already executing.".to_owned(),
            ));
        }
        active.insert(frame.run_id, Arc::clone(frame));
        Ok(())
    }

    /// Queues a run job behind the runs already started and spawns its task.
    ///
    /// The future is boxed so the type checker sees a `Send` boundary: a run that ends
    /// continues its caller, which may start another run.
    pub(crate) fn spawn_run(
        self: &Arc<Self>,
        frame: Arc<RunFrame>,
        spec: RunSpec,
        state: Option<RunState>,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let inner = Arc::clone(self);
        Box::pin(async move {
            let release = Release {
                inner: Arc::clone(&inner),
                frame: Arc::clone(&frame),
            };
            // Take a place in the queue now, in the order runs were started: the
            // semaphore serves waiters in the order of their first poll.
            let mut acquire = Box::pin(Arc::clone(&inner.slots).acquire_owned());
            let first = poll_fn(|cx| Poll::Ready(acquire.as_mut().poll(cx))).await;
            let acquire: Acquire = match first {
                Poll::Ready(result) => Box::pin(std::future::ready(result)),
                Poll::Pending => acquire,
            };
            tokio::spawn(async move {
                let _release = release;
                executor::run(RunJob {
                    frame,
                    spec,
                    acquire,
                    state,
                })
                .await;
            });
        })
    }

    /// Saves the state of a run that now only waits, hands its reporter back to the
    /// engine, and drops it from the active table. Call with the control lock held.
    pub(crate) async fn release_to_waiting_locked(
        &self,
        frame: &RunFrame,
    ) -> Result<(), EngineError> {
        let now = self.services.clock.now();
        self.services
            .store
            .set_run_status(frame.run_id, RunStatus::Waiting, None, now)
            .await
            .map_err(|error| match error {
                StoreError::Conflict(_) => EngineError::Conflict("The run already ended.".into()),
                other => EngineError::Store(other),
            })?;
        if let Some(reporter) = frame.take_reporter() {
            self.keep_reporter(frame.run_id, reporter);
        }
        frame.emit(RunEventKind::RunWaiting);
        Ok(())
    }

    /// Finishes a run: saves the terminal status, tells the caller, tells a waiting
    /// parent, cancels unfinished children, and reports the result.
    pub(crate) async fn finish_run(
        self: &Arc<Self>,
        frame: &Arc<RunFrame>,
        status: RunStatus,
        error: Option<RunError>,
        output: Vec<Item>,
    ) {
        let _guard = self.control.lock().await;
        self.finish_run_locked(frame, status, error, output).await;
    }

    /// [`Inner::finish_run`] with the control lock already held.
    pub(crate) async fn finish_run_locked(
        &self,
        frame: &Arc<RunFrame>,
        status: RunStatus,
        error: Option<RunError>,
        output: Vec<Item>,
    ) {
        frame.close_inbox();
        let (status, error) = {
            let mut finalizing = frame
                .finalizing
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *finalizing = true;
            if frame.user_cancel.is_cancelled() {
                (RunStatus::Cancelled, None)
            } else {
                (status, error)
            }
        };
        let error = error.map(|run_error| RunError {
            node_id: run_error.node_id,
            error: frame.redactor.error(&run_error.error),
        });
        let output = frame.redactor.items(&output);
        let now = self.services.clock.now();
        match self
            .services
            .store
            .set_run_status(frame.run_id, status, error.clone(), now)
            .await
        {
            Ok(()) => {}
            Err(StoreError::Conflict(_)) => {
                tracing::warn!(run = %frame.run_id, "the run had already ended in the store");
            }
            Err(error) => {
                frame.report(Err(EngineError::Store(error)));
                return;
            }
        }
        if matches!(status, RunStatus::Failed | RunStatus::Cancelled) {
            self.cancel_leftover_steps(frame.run_id, now).await;
        }
        let result = RunResult {
            status,
            output,
            error,
        };
        if frame.parent_run.is_some() {
            crate::subworkflow::notify_parent_locked(self, frame.run_id, &result).await;
        }
        if matches!(status, RunStatus::Failed | RunStatus::Cancelled) {
            crate::subworkflow::cancel_descendants_locked(self, frame.run_id).await;
        }
        // A finished child is kept while its parent still needs its result; the child
        // is deleted later, when the parent ends or its wait is claimed with the result.
        self.cleanup_discardable_children_locked(frame.run_id).await;
        if let Some(parent) = frame.parent_run {
            self.cleanup_discardable_children_locked(parent).await;
        }
        let discard = Self::discards(&frame.workflow.settings, status);
        let parent_active = match frame.parent_run {
            Some(parent) => match self.services.store.load_run(parent).await {
                Ok(Some(state)) => !state.run.status.is_terminal(),
                Ok(None) => false,
                Err(error) => {
                    tracing::warn!(run = %frame.run_id, %error, "could not read the parent run");
                    true
                }
            },
            None => false,
        };
        if discard
            && !parent_active
            && self
                .services
                .store
                .load_run(frame.run_id)
                .await
                .ok()
                .flatten()
                .is_some()
            && let Err(error) = self.services.store.delete_run(frame.run_id).await
        {
            tracing::warn!(run = %frame.run_id, %error, "could not delete the finished run");
        }
        frame.emit(RunEventKind::RunFinished {
            status,
            error: result.error.clone(),
        });
        self.drop_channel(frame.run_id);
        frame.report(Ok(result));
    }

    /// Whether a finished run with these settings is not kept.
    fn discards(settings: &ironpipe_core::Settings, status: RunStatus) -> bool {
        match settings.save_runs {
            ironpipe_core::SaveRuns::All => false,
            ironpipe_core::SaveRuns::Failed => status != RunStatus::Failed,
            ironpipe_core::SaveRuns::None => true,
        }
    }

    /// Deletes the finished children of `parent` whose own `save_runs` setting discards
    /// them, once their result is no longer needed: either the parent ended, or every
    /// wait of the parent for the child is claimed with the child's result in its claim.
    /// A child with no wait yet is kept, because the parent may still save one. Call
    /// with the control lock held.
    pub(crate) async fn cleanup_discardable_children_locked(&self, parent: RunId) {
        let store = &self.services.store;
        let parent_terminal = match store.load_run(parent).await {
            Ok(Some(state)) => state.run.status.is_terminal(),
            Ok(None) => true,
            Err(error) => {
                tracing::warn!(run = %parent, %error, "could not read a parent run");
                return;
            }
        };
        let suspensions = if parent_terminal {
            Vec::new()
        } else {
            match store.list_suspensions(parent).await {
                Ok(suspensions) => suspensions,
                Err(error) => {
                    tracing::warn!(run = %parent, %error, "could not list the waits of a parent run");
                    return;
                }
            }
        };
        let mut after = None;
        loop {
            let filter = ironpipe_core::store::RunFilter {
                parent_run_id: Some(parent),
                after,
                limit: RECOVERY_PAGE,
                ..Default::default()
            };
            let page = match store.list_runs(&filter).await {
                Ok(page) => page,
                Err(error) => {
                    tracing::warn!(run = %parent, %error, "could not list the children to clean up");
                    break;
                }
            };
            for summary in &page.runs {
                let Ok(Some(child)) = store.load_run(summary.id).await else {
                    continue;
                };
                if !child.run.status.is_terminal()
                    || !Self::discards(&child.run.run.definition.settings, child.run.status)
                {
                    continue;
                }
                if !parent_terminal {
                    let matching: Vec<&ironpipe_core::store::Suspension> = suspensions
                        .iter()
                        .filter(|suspension| {
                            suspension.cancelled_at.is_none()
                                && suspension.child_run_ids.contains(&summary.id)
                        })
                        .collect();
                    // No wait yet: the parent may still save one. A wait still open, or
                    // claimed without the child's result, still needs the child run.
                    let needed = matching.is_empty()
                        || matching.iter().any(|suspension| {
                            suspension.claimed_at.is_none()
                                || !matches!(
                                    suspension.resume_data,
                                    Some(ResumeData::ChildFinished(_))
                                )
                        });
                    if needed {
                        continue;
                    }
                }
                if let Err(error) = store.delete_run(summary.id).await {
                    tracing::warn!(run = %summary.id, %error, "could not delete a finished child run");
                }
            }
            match page.next {
                Some(cursor) => after = Some(cursor),
                None => break,
            }
        }
    }

    /// Marks the steps a terminal run leaves behind as cancelled.
    async fn cancel_leftover_steps(&self, run_id: RunId, now: chrono::DateTime<chrono::Utc>) {
        let Ok(Some(state)) = self.services.store.load_run(run_id).await else {
            return;
        };
        for step in state
            .steps
            .iter()
            .filter(|step| matches!(step.status, StepStatus::Waiting | StepStatus::Running))
        {
            let cancelled = suspend::with_outcome(step, StepStatus::Cancelled, None, Some(now));
            if let Err(error) = self.services.store.save_step(run_id, cancelled).await {
                tracing::warn!(run = %run_id, %error, "could not mark a step cancelled");
            }
        }
    }

    /// Claims a suspension by ID and continues its run. Call with the control lock
    /// held.
    pub(crate) async fn resume_locked(
        &self,
        suspension: SuspensionId,
        data: ResumeData,
    ) -> Result<(), EngineError> {
        let now = self.services.clock.now();
        let outcome = self
            .services
            .store
            .claim(&ClaimKey::Id(suspension), data.clone(), now)
            .await
            .map_err(from_store)?;
        let claimed = match outcome {
            ClaimOutcome::Claimed(claimed) => *claimed,
            ClaimOutcome::AlreadyClaimed => {
                return Err(EngineError::Conflict(
                    "This wait was already answered.".to_owned(),
                ));
            }
            ClaimOutcome::Cancelled => {
                return Err(EngineError::Conflict("This wait was cancelled.".to_owned()));
            }
            ClaimOutcome::NotFound => {
                return Err(EngineError::NotFound(format!(
                    "The suspension {suspension}"
                )));
            }
        };
        let data = claimed.resume_data.clone().unwrap_or(data);
        self.dispatch_resume_locked(&claimed, data).await
    }

    /// Continues the run of a suspension whose claim is already saved. Call with the
    /// control lock held.
    pub(crate) async fn dispatch_resume_locked(
        &self,
        suspension: &Suspension,
        data: ResumeData,
    ) -> Result<(), EngineError> {
        let Some(state) = self
            .services
            .store
            .load_run(suspension.run_id)
            .await
            .map_err(from_store)?
        else {
            return Err(EngineError::NotFound(format!(
                "The run {}",
                suspension.run_id
            )));
        };
        if state.run.status.is_terminal() {
            return Err(EngineError::Conflict("The run already ended.".to_owned()));
        }
        let Some(step) = state
            .steps
            .iter()
            .find(|step| step.node_id == suspension.node_id)
        else {
            return Err(EngineError::Internal(format!(
                "The step {} of the run {} was not found.",
                suspension.node_id, suspension.run_id
            )));
        };
        if step.status != StepStatus::Waiting {
            return Err(EngineError::Conflict(
                "The step is no longer waiting.".to_owned(),
            ));
        }
        let job = PendingStart {
            node_id: suspension.node_id.clone(),
            seq: step.seq,
            input: step.input.clone(),
            attempts: step.attempts,
            started_at: step.started_at,
            mode: StartMode::Resume { data },
        };
        self.continue_or_push_locked(state, vec![job]).await
    }

    /// Starts the pending steps of a stored run: hands them to its active task, or
    /// activates a new task for it. Call with the control lock held.
    pub(crate) async fn continue_or_push_locked(
        &self,
        state: RunState,
        jobs: Vec<PendingStart>,
    ) -> Result<(), EngineError> {
        let run_id = state.run.run.id;
        if state.run.status.is_terminal() {
            return Err(EngineError::Conflict("The run already ended.".to_owned()));
        }
        if let Some(frame) = self.active_frame(run_id)
            && frame.takes_resumes()
        {
            let mut pushed = true;
            for job in jobs {
                if !frame.push_resume(job) {
                    pushed = false;
                    break;
                }
            }
            return if pushed {
                Ok(())
            } else {
                Err(EngineError::Conflict("The run already ended.".to_owned()))
            };
        }
        let Some(inner) = self.services.inner() else {
            return Err(EngineError::ShuttingDown);
        };
        inner.start_continuation_locked(state, jobs).await
    }

    /// Spawns a task that rebuilds a stored run and continues it. Call with the
    /// control lock held.
    pub(crate) async fn start_continuation_locked(
        self: &Arc<Self>,
        state: RunState,
        jobs: Vec<PendingStart>,
    ) -> Result<(), EngineError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(EngineError::ShuttingDown);
        }
        let run = &state.run.run;
        let run_id = run.id;
        let spec = spec_from_run(run)?;
        let channel = self.channel(run_id, true);
        let reporter = self.take_reporter(run_id);
        let frame = Arc::new(RunFrame::new(
            Arc::clone(&self.services),
            run_id,
            run.workflow_id,
            Arc::new(run.definition.clone()),
            channel,
            reporter,
            run.parent.as_ref().map(|parent| parent.run_id),
        ));
        for job in jobs {
            let _ = frame.push_resume(job);
        }
        self.insert_active(&frame)?;
        self.spawn_run(frame, spec, Some(state)).await;
        Ok(())
    }

    /// Cancels a run and, when it was not executing in this engine, its descendants.
    /// Call with the control lock held.
    pub(crate) async fn cancel_locked(&self, run: RunId) -> Result<(), EngineError> {
        let inactive = self.cancel_one_locked(run).await?;
        if inactive {
            crate::subworkflow::cancel_descendants_locked(self, run).await;
            self.cleanup_discardable_children_locked(run).await;
            if let Ok(Some(state)) = self.services.store.load_run(run).await
                && let Some(parent) = state.run.run.parent
            {
                self.cleanup_discardable_children_locked(parent.run_id)
                    .await;
            }
        }
        Ok(())
    }

    /// Cancels one run. Returns whether it was not executing here, so its children
    /// still have to be cancelled by the caller.
    pub(crate) async fn cancel_one_locked(&self, run: RunId) -> Result<bool, EngineError> {
        if let Some(frame) = self.active_frame(run)
            && frame.takes_resumes()
        {
            let finalizing = frame
                .finalizing
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if *finalizing {
                return Err(EngineError::Conflict("The run already ended.".to_owned()));
            }
            // Cancelling while holding the lock means the run cannot decide its final
            // status between the check and the cancel.
            frame.user_cancel.cancel();
            return Ok(false);
        }
        let Some(state) = self
            .services
            .store
            .load_run(run)
            .await
            .map_err(from_store)?
        else {
            return Err(EngineError::NotFound(format!("The run {run}")));
        };
        if state.run.status.is_terminal() {
            return Err(EngineError::Conflict("The run already ended.".to_owned()));
        }
        let now = self.services.clock.now();
        self.services
            .store
            .set_run_status(run, RunStatus::Cancelled, None, now)
            .await
            .map_err(|error| match error {
                StoreError::Conflict(_) => {
                    EngineError::Conflict("The run already ended.".to_owned())
                }
                other => from_store(other),
            })?;
        for step in state
            .steps
            .iter()
            .filter(|step| matches!(step.status, StepStatus::Waiting | StepStatus::Running))
        {
            let cancelled = suspend::with_outcome(step, StepStatus::Cancelled, None, Some(now));
            if let Err(error) = self.services.store.save_step(run, cancelled).await {
                tracing::warn!(run = %run, %error, "could not mark a step cancelled");
            }
        }
        let output = suspend::last_output(&state.steps);
        let result = RunResult {
            status: RunStatus::Cancelled,
            output,
            error: None,
        };
        if state.run.run.parent.is_some() {
            crate::subworkflow::notify_parent_locked(self, run, &result).await;
        }
        self.cleanup_discardable_children_locked(run).await;
        if let Some(reporter) = self.take_reporter(run) {
            reporter.finish(Ok(result));
        }
        self.channel(run, false).emit(
            now,
            RunEventKind::RunFinished {
                status: RunStatus::Cancelled,
                error: None,
            },
        );
        self.drop_channel(run);
        Ok(true)
    }
}

/// Removes a run from the engine's tables when its task ends, however it ends.
struct Release {
    inner: Arc<Inner>,
    frame: Arc<RunFrame>,
}

impl Drop for Release {
    fn drop(&mut self) {
        self.inner.detach(&self.frame);
    }
}

impl Engine {
    /// Creates an engine.
    #[must_use]
    pub fn new(deps: EngineDeps, config: EngineConfig) -> Self {
        let services = Arc::new(Services {
            clock: deps.clock,
            store: deps.store,
            script: deps.script,
            registry: deps.registry,
            credentials: deps.credentials,
            http: deps.http,
            engine: std::sync::OnceLock::new(),
        });
        let inner = Arc::new(Inner {
            services: Arc::clone(&services),
            slots: Arc::new(Semaphore::new(config.max_concurrent_runs.max(1))),
            channels: Mutex::default(),
            active: Mutex::default(),
            reporters: Mutex::default(),
            control: tokio::sync::Mutex::new(()),
            shutting_down: AtomicBool::new(false),
            public_url: RwLock::new(DEFAULT_PUBLIC_URL.to_owned()),
        });
        let _ = services.engine.set(Arc::downgrade(&inner));
        Self { inner }
    }

    /// An engine that shares the runs and stores of another one.
    pub(crate) fn from_inner(inner: Arc<Inner>) -> Self {
        Self { inner }
    }

    /// Hashes a resume token the way the engine stores it in `suspensions.token_hash`.
    /// Use it to find the suspension of a token from a resume link.
    #[must_use]
    pub fn hash_resume_token(token: &str) -> ironpipe_core::store::TokenHash {
        suspend::hash_token(token)
    }

    /// Sets the public base URL that resume links start with. The default is
    /// `http://localhost:7878`.
    pub fn set_public_url(&self, url: impl Into<String>) {
        *self
            .inner
            .public_url
            .write()
            .unwrap_or_else(PoisonError::into_inner) = url.into();
    }

    /// Stops accepting runs. Queued runs stay `queued` in the store, running ones
    /// continue, and both are picked up by recovery at the next start.
    pub fn shutdown(&self) {
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        self.inner.slots.close();
    }
}

fn invalid(message: impl Into<String>, issues: Vec<ironpipe_core::Issue>) -> EngineError {
    EngineError::Invalid {
        message: message.into(),
        issues,
    }
}

pub(crate) fn from_store(error: StoreError) -> EngineError {
    match error {
        StoreError::NotFound { entity, id } => EngineError::NotFound(format!("The {entity} {id}")),
        StoreError::AlreadyExists(_) => {
            EngineError::Conflict("A run with this ID or key already exists.".to_owned())
        }
        other => EngineError::Store(other),
    }
}

/// The spec of a stored run: everything needed to run it again.
pub(crate) fn spec_from_run(run: &NewRun) -> Result<RunSpec, EngineError> {
    let plan = Plan::build(
        &run.definition,
        &run.trigger_node,
        run.target_node.as_deref(),
        &run.reuse,
    )
    .map_err(|error| EngineError::Internal(format!("The stored run cannot be planned: {error}")))?;
    Ok(RunSpec {
        trigger_node: run.trigger_node.clone(),
        mode: run.mode,
        version_id: run.version_id,
        parent: run.parent.clone(),
        input: run.input.clone(),
        reuse: run.reuse.clone(),
        plan,
    })
}

#[async_trait]
impl RunLauncher for Engine {
    async fn start(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        let inner = &self.inner;
        if inner.shutting_down.load(Ordering::SeqCst) {
            return Err(EngineError::ShuttingDown);
        }
        let services = &inner.services;
        let RunRequest {
            run_id,
            workflow_id,
            version_id,
            definition,
            trigger_node,
            mode,
            input,
            target_node,
            reuse,
            parent,
            dedupe_key,
        } = request;

        // A run that is already queued in the store, such as one made by a schedule, is
        // started as it was stored. Anything else with this ID is a conflict.
        let (run, exists) = match services.store.load_run(run_id).await.map_err(from_store)? {
            Some(state) if state.run.status == RunStatus::Queued => (state.run.run, true),
            Some(_) => {
                return Err(EngineError::Conflict(
                    "A run with this ID already exists and is not queued.".to_owned(),
                ));
            }
            None => (
                NewRun {
                    id: run_id,
                    workflow_id,
                    version_id,
                    definition,
                    trigger_node,
                    mode,
                    input,
                    target_node,
                    reuse,
                    parent,
                    dedupe_key,
                    created_at: services.clock.now(),
                },
                false,
            ),
        };

        let report = validate(&run.definition, &services.registry);
        if !report.is_ok() {
            return Err(invalid(
                "The workflow has problems. Fix them and run it again.",
                report.errors,
            ));
        }
        let is_trigger = run
            .definition
            .node(&run.trigger_node)
            .and_then(|spec| services.registry.get(&spec.node_type, spec.type_version))
            .map(|node| node.descriptor().group == NodeGroup::Trigger);
        match is_trigger {
            Some(true) => {}
            Some(false) => {
                return Err(invalid(
                    format!("The step {} is not a trigger.", run.trigger_node),
                    Vec::new(),
                ));
            }
            None => {
                return Err(invalid(
                    format!("The trigger step {} does not exist.", run.trigger_node),
                    Vec::new(),
                ));
            }
        }
        let plan = Plan::build(
            &run.definition,
            &run.trigger_node,
            run.target_node.as_deref(),
            &run.reuse,
        )
        .map_err(|error| invalid(error.to_string(), Vec::new()))?;

        let (reporter, handle) = RunHandle::channel(run.id);
        let frame = Arc::new(RunFrame::new(
            Arc::clone(services),
            run.id,
            run.workflow_id,
            Arc::new(run.definition.clone()),
            inner.channel(run.id, true),
            Some(reporter),
            run.parent.as_ref().map(|parent| parent.run_id),
        ));
        {
            // Only one start per ID wins, also when two callers race on a queued run.
            let _guard = inner.control.lock().await;
            inner
                .insert_active(&frame)
                .map_err(|_| EngineError::Conflict("This run was already started.".to_owned()))?;
        }
        let spec = RunSpec {
            trigger_node: run.trigger_node.clone(),
            mode: run.mode,
            version_id: run.version_id,
            parent: run.parent.clone(),
            input: run.input.clone(),
            reuse: run.reuse.clone(),
            plan,
        };
        if !exists && let Err(error) = services.store.create_run(run).await {
            inner.detach(&frame);
            return Err(from_store(error));
        }
        inner.spawn_run(frame, spec, None).await;
        Ok(handle)
    }

    async fn resume(&self, suspension: SuspensionId, data: ResumeData) -> Result<(), EngineError> {
        self.inner.resume_locked_and_unlock(suspension, data).await
    }

    async fn cancel(&self, run: RunId) -> Result<(), EngineError> {
        let _guard = self.inner.control.lock().await;
        self.inner.cancel_locked(run).await
    }

    fn subscribe(&self, run: RunId) -> broadcast::Receiver<RunEvent> {
        self.inner.channel(run, false).subscribe()
    }
}

impl Inner {
    /// Acquires the control lock, resumes, and releases it. Returns
    /// [`EngineError::ShuttingDown`] without claiming while the engine stops.
    async fn resume_locked_and_unlock(
        &self,
        suspension: SuspensionId,
        data: ResumeData,
    ) -> Result<(), EngineError> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(EngineError::ShuttingDown);
        }
        let _guard = self.control.lock().await;
        self.resume_locked(suspension, data).await
    }
}
