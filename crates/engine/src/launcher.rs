//! Starting, resuming, and cancelling runs.

use std::{
    collections::HashMap,
    future::poll_fn,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
};

use ironpipe_core::{
    Clock, CredentialResolver, EngineError, NodeGroup, NodeRegistry, ResumeData, RunEvent, RunHandle,
    RunId, RunLauncher, RunRequest, RunStatus, ScriptEngine, SuspensionId, async_trait,
    broadcast,
    store::{NewRun, Store, StoreError},
    validate,
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::{
    context::{Redactor, RunFrame, Services},
    events::RunChannel,
    executor::{self, Acquire, RunJob, RunSpec},
    graph::Plan,
};

/// Channels kept for runs nobody listens to, before unused ones are dropped.
const CHANNEL_SWEEP_THRESHOLD: usize = 256;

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
/// Suspending steps, child runs, and recovery after a crash belong to task 11; the
/// places for them are marked `TASK 11 HOOK` in the source.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine").finish_non_exhaustive()
    }
}

struct Inner {
    services: Arc<Services>,
    slots: Arc<Semaphore>,
    channels: Mutex<HashMap<RunId, Arc<RunChannel>>>,
    active: Mutex<HashMap<RunId, Arc<RunFrame>>>,
    shutting_down: AtomicBool,
}

impl Inner {
    /// The event channel of a run, created if needed. Lock order: `channels`, then
    /// nothing else.
    fn channel(&self, run_id: RunId, live: bool) -> Arc<RunChannel> {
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

    fn active(&self, run_id: RunId) -> Option<Arc<RunFrame>> {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&run_id)
            .cloned()
    }

    fn forget(&self, run_id: RunId) {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&run_id);
        let mut channels = self.channels.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(channel) = channels.remove(&run_id) {
            channel.set_live(false);
        }
    }
}

/// Removes a run from the engine's tables when its task ends, however it ends.
struct Release {
    inner: Arc<Inner>,
    run_id: RunId,
}

impl Drop for Release {
    fn drop(&mut self) {
        self.inner.forget(self.run_id);
    }
}

impl Engine {
    /// Creates an engine.
    #[must_use]
    pub fn new(deps: EngineDeps, config: EngineConfig) -> Self {
        let services = Services {
            clock: deps.clock,
            store: deps.store,
            script: deps.script,
            registry: deps.registry,
            credentials: deps.credentials,
            http: deps.http,
        };
        Self {
            inner: Arc::new(Inner {
                services: Arc::new(services),
                slots: Arc::new(Semaphore::new(config.max_concurrent_runs.max(1))),
                channels: Mutex::default(),
                active: Mutex::default(),
                shutting_down: AtomicBool::new(false),
            }),
        }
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

fn from_store(error: StoreError) -> EngineError {
    match error {
        StoreError::NotFound { entity, id } => EngineError::NotFound(format!("The {entity} {id}")),
        StoreError::AlreadyExists(_) => {
            EngineError::Conflict("A run with this ID or key already exists.".to_owned())
        }
        other => EngineError::Store(other),
    }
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
        let (run, exists) = match services
            .store
            .load_run(run_id)
            .await
            .map_err(from_store)?
        {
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
        let frame = Arc::new(RunFrame {
            services: Arc::clone(services),
            run_id: run.id,
            workflow_id: run.workflow_id,
            workflow: Arc::new(run.definition.clone()),
            channel: inner.channel(run.id, true),
            redactor: Redactor::default(),
            user_cancel: CancellationToken::new(),
            finalizing: Mutex::new(false),
            reporter: Mutex::new(Some(reporter)),
        });
        {
            // Only one start per ID wins, also when two callers race on a queued run.
            let mut active = inner.active.lock().unwrap_or_else(PoisonError::into_inner);
            if active.contains_key(&run.id) {
                return Err(EngineError::Conflict(
                    "This run was already started.".to_owned(),
                ));
            }
            active.insert(run.id, Arc::clone(&frame));
        }
        let release = Release {
            inner: Arc::clone(inner),
            run_id: run.id,
        };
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
            // `release` removes the run again.
            return Err(from_store(error));
        }

        // Take a place in the queue now, in the order runs were started: the semaphore
        // serves waiters in the order of their first poll.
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
            })
            .await;
        });
        Ok(handle)
    }

    // TASK 11 HOOK: claim the suspension, load the run, and continue it.
    async fn resume(
        &self,
        suspension: SuspensionId,
        data: ResumeData,
    ) -> Result<(), EngineError> {
        let _ = data;
        Err(EngineError::Internal(format!(
            "Resuming the suspension {suspension} is not available yet."
        )))
    }

    async fn cancel(&self, run: RunId) -> Result<(), EngineError> {
        let inner = &self.inner;
        if let Some(frame) = inner.active(run) {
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
            return Ok(());
        }
        // Not executing here: a queued run nobody started, or one left over by a crash.
        let services = &inner.services;
        let state = services
            .store
            .load_run(run)
            .await
            .map_err(from_store)?
            .ok_or_else(|| EngineError::NotFound(format!("The run {run}")))?;
        if state.run.status.is_terminal() {
            return Err(EngineError::Conflict("The run already ended.".to_owned()));
        }
        let now = services.clock.now();
        services
            .store
            .set_run_status(run, RunStatus::Cancelled, None, now)
            .await
            .map_err(|error| match error {
                StoreError::Conflict(_) => EngineError::Conflict("The run already ended.".to_owned()),
                other => from_store(other),
            })?;
        inner.channel(run, false).emit(
            now,
            ironpipe_core::RunEventKind::RunFinished {
                status: RunStatus::Cancelled,
                error: None,
            },
        );
        Ok(())
    }

    fn subscribe(&self, run: RunId) -> broadcast::Receiver<RunEvent> {
        self.inner.channel(run, false).subscribe()
    }
}
