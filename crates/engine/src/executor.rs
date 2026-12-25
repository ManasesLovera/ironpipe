//! Step execution.
//!
//! One task per run owns all of the run's graph state and decides what happens next, so
//! nothing about readiness, joins, or the final status is ever decided by two tasks at
//! once. Steps run in their own tasks, at most [`MAX_PARALLEL_STEPS`] at a time, and
//! report back through a [`JoinSet`]. A step task saves its own record before and after
//! every attempt and sends the matching event afterwards.
//!
//! A step that suspends leaves its node waiting while the other branches continue. When
//! no step is running and none is ready, the run saves its status as `waiting`, hands a
//! waiting caller's reporter back to the engine, and its task ends, releasing the slot
//! and everything it held in memory. A resume rebuilds the graph from the saved steps
//! and continues the waiting nodes.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    future::Future,
    panic::AssertUnwindSafe,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use futures_util::FutureExt;
use ironpipe_core::{
    ERROR_PORT, EngineError, Item, JsonMap, LogEntry, LogLevel, MAIN_PORT, Node, NodeError,
    NodeOutcome, NodeSpec, OnError, ParentRun, PortMap, ResumeData, Retry, RunError, RunEventKind,
    RunInfo, RunMode, RunResult, RunStatus, StepData, StepStatus, StepSummary, SuspendRequest,
    SuspensionId, VersionId,
    limits::{MAX_ATTEMPTS, MAX_PARALLEL_STEPS},
    store::{RunState, StepRecord, StoreError},
};
use serde_json::{Value, json};
use tokio::{
    sync::{AcquireError, OwnedSemaphorePermit},
    task::JoinSet,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{
    context::{RunFrame, RunShared, StepContext, StepIo},
    graph::Plan,
    suspend::{self, PendingStart, ResumeToken, StartMode},
};

/// Longest wait between two attempts of a step.
const MAX_BACKOFF: Duration = Duration::from_secs(3600);

/// A waiting place in the queue of runs.
pub(crate) type Acquire =
    Pin<Box<dyn Future<Output = Result<OwnedSemaphorePermit, AcquireError>> + Send>>;

/// What a run was asked to do.
pub(crate) struct RunSpec {
    pub(crate) trigger_node: String,
    pub(crate) mode: RunMode,
    pub(crate) version_id: Option<VersionId>,
    pub(crate) parent: Option<ParentRun>,
    pub(crate) input: Vec<Item>,
    pub(crate) reuse: BTreeMap<String, PortMap>,
    pub(crate) plan: Plan,
}

/// Everything a run task needs.
pub(crate) struct RunJob {
    pub(crate) frame: Arc<RunFrame>,
    pub(crate) spec: RunSpec,
    pub(crate) acquire: Acquire,
    /// The saved run to continue, or `None` for a new run.
    pub(crate) state: Option<RunState>,
}

/// How the graph loop ended.
enum End {
    Completed,
    Failed(RunError),
    Cancelled,
    TimedOut,
    /// The run saved its waiting state and let its task end.
    Waiting,
}

/// Waits in the queue, then runs to the end.
pub(crate) async fn run(job: RunJob) {
    let RunJob {
        frame,
        spec,
        acquire,
        state,
    } = job;
    let permit = tokio::select! {
        biased;
        () = frame.user_cancel.cancelled() => {
            finish_now(&frame, End::Cancelled).await;
            return;
        }
        permit = acquire => match permit {
            Ok(permit) => permit,
            Err(_) => {
                // The engine is shutting down. The run stays where it was for recovery.
                frame.report(Err(EngineError::ShuttingDown));
                return;
            }
        },
    };
    execute(frame, spec, state).await;
    // The slot is held until the run ended or released itself, and not a moment longer.
    drop(permit);
}

/// Finishes a run that found nothing to do, such as one cancelled before its slot.
async fn finish_now(frame: &Arc<RunFrame>, end: End) {
    let Some(inner) = frame.inner_arc() else {
        return;
    };
    match end {
        End::Completed => {
            inner
                .finish_run(frame, RunStatus::Success, None, Vec::new())
                .await
        }
        End::Failed(error) => {
            inner
                .finish_run(frame, RunStatus::Failed, Some(error), Vec::new())
                .await;
        }
        End::TimedOut => {
            let error = run_timeout_error(frame.workflow.settings.timeout_ms);
            inner
                .finish_run(frame, RunStatus::Failed, Some(error), Vec::new())
                .await;
        }
        End::Cancelled | End::Waiting => {
            inner
                .finish_run(frame, RunStatus::Cancelled, None, Vec::new())
                .await;
        }
    }
}

fn run_timeout_error(timeout_ms: u64) -> RunError {
    RunError {
        node_id: None,
        error: NodeError::new(
            "run_timeout",
            format!(
                "The run took longer than {timeout_ms} ms and was stopped. Raise the timeout in the workflow settings."
            ),
        ),
    }
}

/// Active time a run already spent, for a resumed or recovered run.
///
/// Every step that ran contributes the interval from its start to its end, or, for a
/// step that is still waiting or was interrupted in the middle of a wait, to the
/// creation of its latest suspension. The intervals its claimed suspensions waited
/// between creation and claim are taken out. The remaining intervals of all steps are
/// merged, so parallel branches count once, as the run's own active time. A run timeout
/// counts active time, not time spent waiting; time spent between retries is not
/// tracked.
fn active_consumed(
    stored: &RunState,
    suspensions: &[ironpipe_core::store::Suspension],
) -> Duration {
    let mut intervals: Vec<(i64, i64)> = Vec::new();
    for step in &stored.steps {
        let Some(start) = step.started_at else {
            continue;
        };
        let waits: Vec<&ironpipe_core::store::Suspension> = suspensions
            .iter()
            .filter(|suspension| suspension.node_id == step.node_id)
            .collect();
        let cut = match step.ended_at {
            Some(end) => end,
            None => {
                let Some(latest) = waits
                    .iter()
                    .filter(|suspension| suspension.cancelled_at.is_none())
                    .map(|suspension| suspension.created_at)
                    .max()
                else {
                    continue;
                };
                latest
            }
        };
        let start_ms = start.timestamp_millis();
        let cut_ms = cut.timestamp_millis();
        if cut_ms <= start_ms {
            continue;
        }
        let mut waited: Vec<(i64, i64)> = waits
            .iter()
            .filter_map(|suspension| {
                let claimed = suspension.claimed_at?;
                let from = suspension.created_at.timestamp_millis().max(start_ms);
                let to = claimed.timestamp_millis().min(cut_ms);
                (to > from).then_some((from, to))
            })
            .collect();
        waited.sort_unstable();
        let mut cursor = start_ms;
        for (from, to) in waited {
            if from > cursor {
                intervals.push((cursor, from));
            }
            cursor = cursor.max(to);
        }
        if cursor < cut_ms {
            intervals.push((cursor, cut_ms));
        }
    }
    intervals.sort_unstable();
    let mut total: u64 = 0;
    let mut merged: Option<(i64, i64)> = None;
    for (from, to) in intervals {
        match merged {
            Some((begin, end)) if from <= end => merged = Some((begin, end.max(to))),
            Some((begin, end)) => {
                total = total.saturating_add(u64::try_from(end - begin).unwrap_or(0));
                merged = Some((from, to));
            }
            None => merged = Some((from, to)),
        }
    }
    if let Some((begin, end)) = merged {
        total = total.saturating_add(u64::try_from(end - begin).unwrap_or(0));
    }
    Duration::from_millis(total)
}

async fn execute(frame: Arc<RunFrame>, spec: RunSpec, stored: Option<RunState>) {
    let Some(inner) = frame.inner_arc() else {
        return;
    };
    let services = Arc::clone(&frame.services);
    let now = services.clock.now();
    let started_at = stored
        .as_ref()
        .and_then(|state| state.run.started_at)
        .unwrap_or(now);
    if let Err(error) = services
        .store
        .set_run_status(frame.run_id, RunStatus::Running, None, now)
        .await
    {
        let mapped = match error {
            StoreError::Conflict(_) => EngineError::Conflict("The run already ended.".to_owned()),
            other => EngineError::Store(other),
        };
        frame.report(Err(mapped));
        return;
    }
    if stored.is_none() {
        frame.emit(RunEventKind::RunStarted);
    }

    let vars = match services.store.list_variables().await {
        Ok(vars) => vars.into_iter().collect::<JsonMap>(),
        Err(error) => {
            let error = RunError {
                node_id: None,
                error: error.into(),
            };
            inner
                .finish_run(&frame, RunStatus::Failed, Some(error), Vec::new())
                .await;
            return;
        }
    };
    let settings = &frame.workflow.settings;
    let tz = settings.timezone.parse::<Tz>().unwrap_or_else(|_| {
        tracing::debug!(run = %frame.run_id, "unknown time zone, using UTC");
        Tz::UTC
    });
    let budget = match (settings.timeout_ms > 0, &stored) {
        (false, _) => None,
        (true, None) => Some(Duration::from_millis(settings.timeout_ms)),
        (true, Some(state)) => {
            let suspensions = services
                .store
                .list_suspensions(frame.run_id)
                .await
                .unwrap_or_default();
            let total = Duration::from_millis(settings.timeout_ms);
            Some(total.saturating_sub(active_consumed(state, &suspensions)))
        }
    };
    let info = RunInfo {
        run_id: frame.run_id,
        workflow_id: frame.workflow_id,
        workflow_name: frame.workflow.name.clone(),
        mode: spec.mode,
        trigger_node: spec.trigger_node.clone(),
        started_at,
        parent_run_id: spec.parent.as_ref().map(|parent| parent.run_id),
        depth: spec.parent.as_ref().map_or(0, |parent| parent.depth),
    };
    let shared = Arc::new(RunShared {
        abort: frame.user_cancel.child_token(),
        frame: Arc::clone(&frame),
        info,
        vars: Arc::new(vars),
        tz,
    });

    let (mut driver, playback) = Driver::new(Arc::clone(&shared), spec, stored.as_ref());
    if let Some(end) = playback.end {
        let (status, error, updates) = match end {
            PlaybackEnd::Failed { error, updates } => (RunStatus::Failed, Some(error), updates),
            PlaybackEnd::Cancelled { updates } => (RunStatus::Cancelled, None, updates),
        };
        for update in updates {
            if let Err(error) = services.store.save_step(frame.run_id, update).await {
                tracing::warn!(run = %frame.run_id, %error, "could not save the state of an interrupted step");
            }
        }
        let output = driver.last_output();
        inner.finish_run(&frame, status, error, output).await;
        return;
    }

    let end = driver.drive(budget, playback.starts).await;
    let output = driver.last_output();
    match end {
        End::Completed => {
            inner
                .finish_run(&frame, RunStatus::Success, None, output)
                .await;
        }
        End::Failed(error) => {
            inner
                .finish_run(&frame, RunStatus::Failed, Some(error), output)
                .await;
        }
        End::Cancelled => {
            inner
                .finish_run(&frame, RunStatus::Cancelled, None, output)
                .await;
        }
        End::TimedOut => {
            let error = run_timeout_error(settings.timeout_ms);
            inner
                .finish_run(&frame, RunStatus::Failed, Some(error), output)
                .await;
        }
        End::Waiting => {}
    }
}

impl RunFrame {
    /// Gives the caller of `start` its result.
    pub(crate) fn report(&self, result: Result<RunResult, EngineError>) {
        let reporter = self
            .reporter
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(reporter) = reporter {
            reporter.finish(result);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeState {
    Pending,
    Running,
    Waiting,
    Done,
}

/// How a step task ended, as far as the graph is concerned.
enum StepResult {
    /// The step has output, also when its error was handled by `on_error`.
    Finished(Arc<PortMap>),
    /// The step failed and `on_error` is `stop`.
    Failed(NodeError),
    /// The run stopped the step.
    Cancelled,
    /// The step saved a suspension; its node waits.
    Suspended,
}

type StepDone = Result<(usize, u64, StepResult), StoreError>;

/// What starting a fresh or saved run needs besides its graph.
struct Playback {
    starts: Vec<PendingStart>,
    end: Option<PlaybackEnd>,
}

/// A saved run that cannot continue and ends while its state is rebuilt.
enum PlaybackEnd {
    Failed {
        error: RunError,
        updates: Vec<StepRecord>,
    },
    Cancelled {
        updates: Vec<StepRecord>,
    },
}

/// How the graph loop ended with nothing left to start.
enum Settled {
    Completed,
    Waiting,
    Failed(RunError),
}

/// What releasing a waiting run led to.
enum Release {
    Released,
    Continued,
    Ended(End),
}

/// The state of one run's graph. Only the run task touches it.
struct Driver {
    shared: Arc<RunShared>,
    plan: Plan,
    input: Vec<Item>,
    mock_allowed: bool,
    /// Incoming edges that are not decided yet, per plan node.
    waiting: Vec<usize>,
    state: Vec<NodeState>,
    /// Output of finished steps. `None` for steps that were skipped or have not ended.
    outputs: Vec<Option<Arc<PortMap>>>,
    /// Steps whose incoming edges are all decided, in file order.
    ready: BTreeSet<usize>,
    steps: BTreeMap<String, StepData>,
    next_seq: u64,
    last: Option<(u64, Vec<Item>)>,
    running: JoinSet<StepDone>,
    tasks: HashMap<tokio::task::Id, usize>,
    /// Plan index by step ID.
    position: HashMap<String, usize>,
    /// Safe steps a crash interrupted, waiting for their rerun to start.
    held: BTreeSet<usize>,
    /// Resumes that arrived before their step's task reported that it waits.
    deferred: HashMap<usize, Vec<PendingStart>>,
}

impl Driver {
    fn new(shared: Arc<RunShared>, spec: RunSpec, playback: Option<&RunState>) -> (Self, Playback) {
        let RunSpec {
            plan,
            input,
            reuse,
            mode,
            version_id,
            ..
        } = spec;
        let count = plan.nodes.len();
        let position: HashMap<String, usize> = plan
            .nodes
            .iter()
            .enumerate()
            .map(|(at, node)| (shared.frame.workflow.nodes[node.index].id.clone(), at))
            .collect();
        let mut driver = Self {
            waiting: plan.nodes.iter().map(|node| node.incoming.len()).collect(),
            state: vec![NodeState::Pending; count],
            outputs: vec![None; count],
            ready: BTreeSet::new(),
            steps: BTreeMap::new(),
            next_seq: 1,
            last: None,
            running: JoinSet::new(),
            tasks: HashMap::new(),
            mock_allowed: mode == RunMode::Manual && version_id.is_none(),
            shared,
            plan,
            input,
            position,
            held: BTreeSet::new(),
            deferred: HashMap::new(),
        };
        for at in 0..count {
            if driver.waiting[at] == 0 && !driver.plan.nodes[at].reused {
                driver.ready.insert(at);
            }
        }
        for at in 0..count {
            if !driver.plan.nodes[at].reused {
                continue;
            }
            let id = driver.node_spec(at).id.clone();
            let output = reuse.get(&id).cloned().unwrap_or_default();
            driver.state[at] = NodeState::Done;
            driver.steps.insert(id, step_data(&output));
            driver.outputs[at] = Some(Arc::new(output));
            driver.propagate(at);
        }
        let mut result = Playback {
            starts: Vec::new(),
            end: None,
        };
        if let Some(stored) = playback {
            result = driver.playback(stored);
        }
        (driver, result)
    }

    /// Rebuilds the graph from stored steps: finished steps keep their output, waiting
    /// steps stay waiting, and interrupted steps are rerun when they are safe to repeat
    /// and fail the run with `interrupted` otherwise.
    fn playback(&mut self, stored: &RunState) -> Playback {
        let mut result = Playback {
            starts: Vec::new(),
            end: None,
        };
        let mut records: Vec<&StepRecord> = stored.steps.iter().collect();
        records.sort_by_key(|record| (record.seq, record.node_id.clone()));
        let mut running: Vec<&StepRecord> = Vec::new();
        let mut failed: Option<&StepRecord> = None;
        let mut cancelled = false;
        for record in records {
            let Some(&at) = self.position.get(&record.node_id) else {
                continue;
            };
            if self.plan.nodes[at].reused {
                continue;
            }
            // Upstream steps may have made this node ready before its own record is
            // read; the record decides its state instead.
            self.ready.remove(&at);
            self.next_seq = self.next_seq.max(record.seq + 1);
            match record.status {
                StepStatus::Success => {
                    let output = record.output.clone().unwrap_or_default();
                    self.complete(at, record.seq, Arc::new(output));
                }
                StepStatus::Skipped => {
                    self.state[at] = NodeState::Done;
                    self.propagate(at);
                }
                StepStatus::Waiting => {
                    self.state[at] = NodeState::Waiting;
                }
                StepStatus::Failed if record.output.is_some() => {
                    let output = record.output.clone().unwrap_or_default();
                    self.complete(at, record.seq, Arc::new(output));
                }
                StepStatus::Failed => {
                    if failed.is_none() {
                        failed = Some(record);
                    }
                }
                StepStatus::Cancelled => cancelled = true,
                StepStatus::Running => running.push(record),
            }
        }
        let now = self.shared.frame.services.clock.now();
        if let Some(record) = failed {
            let error = RunError {
                node_id: Some(record.node_id.clone()),
                error: record.error.clone().unwrap_or_else(|| {
                    NodeError::new("failed", "The step failed when the app stopped.")
                }),
            };
            let updates = running
                .iter()
                .map(|step| suspend::with_outcome(step, StepStatus::Cancelled, None, Some(now)))
                .collect();
            result.end = Some(PlaybackEnd::Failed { error, updates });
            return result;
        }
        if cancelled {
            let updates = running
                .iter()
                .map(|step| suspend::with_outcome(step, StepStatus::Cancelled, None, Some(now)))
                .collect();
            result.end = Some(PlaybackEnd::Cancelled { updates });
            return result;
        }
        if running.is_empty() {
            return result;
        }
        let mut safe = Vec::new();
        let mut unsafe_record: Option<&StepRecord> = None;
        for record in &running {
            if self.is_safe_to_repeat(record.node_id.as_str()) {
                safe.push(*record);
            } else if unsafe_record.is_none() {
                unsafe_record = Some(*record);
            }
        }
        if let Some(record) = unsafe_record {
            let error = NodeError::new(
                "interrupted",
                format!(
                    "The step {:?} was interrupted when the app stopped. It is not safe to repeat, so the run stopped.",
                    record.node_id
                ),
            );
            let run_error = RunError {
                node_id: Some(record.node_id.clone()),
                error: error.clone(),
            };
            let updates = running
                .iter()
                .map(|step| {
                    if step.node_id == record.node_id {
                        suspend::with_outcome(
                            step,
                            StepStatus::Failed,
                            Some(error.clone()),
                            Some(now),
                        )
                    } else {
                        suspend::with_outcome(step, StepStatus::Cancelled, None, Some(now))
                    }
                })
                .collect();
            result.end = Some(PlaybackEnd::Failed {
                error: run_error,
                updates,
            });
            return result;
        }
        for record in safe {
            if let Some(&at) = self.position.get(&record.node_id) {
                self.held.insert(at);
                self.ready.remove(&at);
            }
            result.starts.push(PendingStart {
                node_id: record.node_id.clone(),
                seq: record.seq,
                input: record.input.clone(),
                attempts: record.attempts,
                started_at: None,
                mode: StartMode::Rerun,
            });
        }
        result
    }

    fn is_safe_to_repeat(&self, node_id: &str) -> bool {
        let Some(&at) = self.position.get(node_id) else {
            return false;
        };
        let spec = self.node_spec(at);
        self.shared
            .frame
            .services
            .registry
            .get(&spec.node_type, spec.type_version)
            .is_some_and(|node| node.descriptor().safe_to_repeat)
    }

    fn node_spec(&self, at: usize) -> &NodeSpec {
        &self.shared.frame.workflow.nodes[self.plan.nodes[at].index]
    }

    /// Items of the step that started last among those that produced output.
    fn last_output(&self) -> Vec<Item> {
        self.last
            .as_ref()
            .map(|(_, items)| items.clone())
            .unwrap_or_default()
    }

    /// Runs the graph to its end, or until the run is cancelled, out of time, or all
    /// that is left waits.
    async fn drive(&mut self, budget: Option<Duration>, initial: Vec<PendingStart>) -> End {
        let deadline = budget.map(|budget| tokio::time::Instant::now() + budget);
        let timer = async {
            match budget {
                Some(budget) => tokio::time::sleep(budget).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(timer);
        let cancel = self.shared.frame.user_cancel.clone();
        let mut initial = Some(initial);
        let end = 'drive: loop {
            let mut pending = initial.take().unwrap_or_default();
            if pending.is_empty() {
                pending = self.shared.frame.take_jobs();
            }
            for start in pending {
                if let Some(end) = self.apply_pending(start) {
                    break 'drive end;
                }
            }
            // Cancellation and the deadline are checked outside the select too: saving
            // inline steps or taking the control lock can take a while, and a cancel or a
            // timeout that arrives then must not be lost when the run goes to sleep.
            if cancel.is_cancelled() {
                break End::Cancelled;
            }
            if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
                break End::TimedOut;
            }
            match self.dispatch().await {
                Ok(None) => {}
                Ok(Some(error)) => break End::Failed(error),
                Err(error) => break End::Failed(storage_failure(error)),
            }
            if cancel.is_cancelled() {
                break End::Cancelled;
            }
            if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
                break End::TimedOut;
            }
            if self.running.is_empty() {
                match self.settle() {
                    Settled::Completed => break End::Completed,
                    Settled::Failed(error) => break End::Failed(error),
                    Settled::Waiting => match self.try_release(deadline).await {
                        Release::Released => break End::Waiting,
                        Release::Continued => continue,
                        Release::Ended(end) => break end,
                    },
                }
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => break End::Cancelled,
                () = &mut timer => break End::TimedOut,
                () = self.shared.frame.resume_notify.notified() => {}
                joined = self.running.join_next_with_id() => {
                    if let Some(end) = joined.and_then(|joined| self.on_joined(joined)) {
                        break end;
                    }
                }
            }
        };
        if !matches!(end, End::Completed | End::Waiting) {
            self.shared.abort.cancel();
            while let Some(joined) = self.running.join_next().await {
                if let Ok(Err(error)) = joined {
                    tracing::warn!(run = %self.shared.info.run_id, %error, "a stopped step could not save its state");
                }
            }
        }
        end
    }

    /// The end of a graph with nothing left to start or wait for.
    fn settle(&self) -> Settled {
        if self.state.iter().all(|s| *s == NodeState::Done) {
            return Settled::Completed;
        }
        if self.state.contains(&NodeState::Waiting) {
            return Settled::Waiting;
        }
        // Validation rejects cycles, so this means a bug. Failing loudly beats hanging.
        tracing::error!(run = %self.shared.info.run_id, "the run graph got stuck");
        Settled::Failed(RunError {
            node_id: None,
            error: NodeError::new(
                "graph_stuck",
                "The run could not continue because the workflow graph is not valid.",
            ),
        })
    }

    /// Saves the waiting state of a run whose remaining steps all wait, and releases
    /// its memory. A resume that arrived in the meantime continues it instead.
    async fn try_release(&mut self, deadline: Option<tokio::time::Instant>) -> Release {
        let Some(inner) = self.shared.frame.inner_arc() else {
            return Release::Ended(End::Cancelled);
        };
        let guard = inner.control.lock().await;
        // A cancel accepted while the run was settling must win over waiting.
        if self.shared.frame.user_cancel.is_cancelled() {
            drop(guard);
            return Release::Ended(End::Cancelled);
        }
        if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
            drop(guard);
            return Release::Ended(End::TimedOut);
        }
        let jobs = self.shared.frame.take_jobs();
        if !jobs.is_empty() {
            drop(guard);
            for job in jobs {
                if let Some(end) = self.apply_pending(job) {
                    return Release::Ended(end);
                }
            }
            return Release::Continued;
        }
        self.shared.frame.close_inbox();
        let outcome = inner.release_to_waiting_locked(&self.shared.frame).await;
        drop(guard);
        match outcome {
            Ok(()) => Release::Released,
            Err(EngineError::Store(error)) => {
                self.shared.frame.report(Err(EngineError::Store(error)));
                Release::Ended(End::Cancelled)
            }
            Err(_) => Release::Ended(End::Cancelled),
        }
    }

    fn on_joined(
        &mut self,
        joined: Result<(tokio::task::Id, StepDone), tokio::task::JoinError>,
    ) -> Option<End> {
        match joined {
            Err(join_error) => {
                let node_id = self
                    .tasks
                    .remove(&join_error.id())
                    .map(|at| self.node_spec(at).id.clone());
                tracing::error!(run = %self.shared.info.run_id, %join_error, "a step task failed");
                Some(End::Failed(RunError {
                    node_id,
                    error: NodeError::new("internal", "The engine failed while running the step."),
                }))
            }
            Ok((id, Err(error))) => {
                self.tasks.remove(&id);
                Some(End::Failed(storage_failure(error)))
            }
            Ok((id, Ok((at, seq, result)))) => {
                self.tasks.remove(&id);
                if !matches!(result, StepResult::Suspended) {
                    let stale = self.deferred.remove(&at);
                    if let Some(stale) = stale {
                        tracing::warn!(
                            run = %self.shared.info.run_id,
                            counted = stale.len(),
                            "resumes arrived for a step that did not wait"
                        );
                    }
                }
                match result {
                    StepResult::Finished(output) => {
                        self.complete(at, seq, output);
                        None
                    }
                    StepResult::Failed(error) => Some(End::Failed(RunError {
                        node_id: Some(self.node_spec(at).id.clone()),
                        error,
                    })),
                    StepResult::Cancelled => None,
                    StepResult::Suspended => {
                        self.state[at] = NodeState::Waiting;
                        let deferred = self.deferred.remove(&at).unwrap_or_default();
                        for start in deferred {
                            if let Some(end) = self.apply_pending(start) {
                                return Some(end);
                            }
                        }
                        None
                    }
                }
            }
        }
    }

    /// Starts every ready step the limit allows. Steps that need no task, such as
    /// skipped and disabled ones, are settled at once, which can make more steps ready.
    async fn dispatch(&mut self) -> Result<Option<RunError>, StoreError> {
        while let Some(&at) = self.ready.iter().next() {
            let inline =
                !self.any_delivered(at) || self.node_spec(at).disabled || self.mocked(at).is_some();
            if !inline && self.running.len() >= MAX_PARALLEL_STEPS {
                break;
            }
            self.ready.remove(&at);
            if let Some(error) = self.start(at).await? {
                return Ok(Some(error));
            }
        }
        Ok(None)
    }

    /// Whether any incoming edge of the step delivers items. A trigger always starts.
    fn any_delivered(&self, at: usize) -> bool {
        Some(at) == self.plan.trigger
            || self.plan.nodes[at]
                .incoming
                .iter()
                .any(|edge| self.delivered(edge.from, &edge.output).is_some())
    }

    fn delivered(&self, from: usize, output: &str) -> Option<&Vec<Item>> {
        self.outputs[from]
            .as_ref()?
            .get(output)
            .filter(|items| !items.is_empty())
    }

    /// The step's input: delivered items grouped by input, in the order of the edges in
    /// the file.
    fn assemble(&self, at: usize) -> PortMap {
        if Some(at) == self.plan.trigger {
            return PortMap::from([(MAIN_PORT.to_owned(), self.input.clone())]);
        }
        let mut input = PortMap::new();
        for edge in &self.plan.nodes[at].incoming {
            if let Some(items) = self.delivered(edge.from, &edge.output) {
                input
                    .entry(edge.input.clone())
                    .or_default()
                    .extend(items.iter().cloned());
            }
        }
        input
    }

    /// The mock output of a step in a run that may use it.
    fn mocked(&self, at: usize) -> Option<&Vec<Item>> {
        if self.mock_allowed {
            self.node_spec(at).mock_output.as_ref()
        } else {
            None
        }
    }

    fn first_output(&self, spec: &NodeSpec) -> String {
        self.shared
            .frame
            .services
            .registry
            .get(&spec.node_type, spec.type_version)
            .and_then(|node| node.outputs(&spec.params).into_iter().next())
            .unwrap_or_else(|| MAIN_PORT.to_owned())
    }

    /// Spawns the task of one step attempt loop. `mode` says whether it runs the step
    /// or continues a suspended one.
    fn spawn_step(
        &mut self,
        at: usize,
        seq: u64,
        input: PortMap,
        mode: StepMode,
        attempts_before: u32,
        started_at: Option<DateTime<Utc>>,
    ) -> Option<End> {
        let workflow = Arc::clone(&self.shared.frame.workflow);
        let spec = &workflow.nodes[self.plan.nodes[at].index];
        let Some(node) = self
            .shared
            .frame
            .services
            .registry
            .get(&spec.node_type, spec.type_version)
        else {
            return Some(End::Failed(RunError {
                node_id: Some(spec.id.clone()),
                error: NodeError::new(
                    "node_type_unknown",
                    format!(
                        "The step type {} version {} is not available.",
                        spec.node_type, spec.type_version
                    ),
                ),
            }));
        };
        self.state[at] = NodeState::Running;
        let job = StepJob {
            shared: Arc::clone(&self.shared),
            at,
            seq,
            node_index: self.plan.nodes[at].index,
            node,
            input,
            steps: Arc::new(self.steps.clone()),
            token: self.shared.abort.child_token(),
            mode,
            attempts_before,
            started_at,
        };
        let handle = self.running.spawn(run_step(job));
        self.tasks.insert(handle.id(), at);
        None
    }

    /// Starts a step that a resume or a crash recovery brought back.
    fn apply_pending(&mut self, start: PendingStart) -> Option<End> {
        let Some(&at) = self.position.get(&start.node_id) else {
            tracing::warn!(
                run = %self.shared.info.run_id,
                node = %start.node_id,
                "a saved step is not part of the run graph"
            );
            return None;
        };
        match &start.mode {
            StartMode::Resume { .. } => match self.state[at] {
                NodeState::Waiting => {}
                NodeState::Running => {
                    // The step saved its suspension but its task has not reported the
                    // `Suspended` result yet. Keep the resume for `on_joined`, which
                    // records the step as waiting right after.
                    self.deferred.entry(at).or_default().push(start);
                    return None;
                }
                _ => {
                    tracing::warn!(
                        run = %self.shared.info.run_id,
                        node = %start.node_id,
                        "a resume arrived for a step that is not waiting"
                    );
                    return None;
                }
            },
            StartMode::Rerun => {
                if !self.held.remove(&at) {
                    tracing::warn!(
                        run = %self.shared.info.run_id,
                        node = %start.node_id,
                        "a rerun arrived for a step that is not held"
                    );
                    return None;
                }
            }
        }
        self.ready.remove(&at);
        let mode = match start.mode {
            StartMode::Resume { data, .. } => StepMode::Resume(Box::new(data)),
            StartMode::Rerun => StepMode::Execute,
        };
        self.spawn_step(
            at,
            start.seq,
            start.input,
            mode,
            start.attempts,
            start.started_at,
        )
    }

    async fn start(&mut self, at: usize) -> Result<Option<RunError>, StoreError> {
        let seq = self.next_seq;
        self.next_seq += 1;
        let workflow = Arc::clone(&self.shared.frame.workflow);
        let spec = &workflow.nodes[self.plan.nodes[at].index];

        if !self.any_delivered(at) {
            self.settle_inline(
                at,
                seq,
                StepStatus::Skipped,
                &PortMap::new(),
                None,
                Vec::new(),
            )
            .await?;
            return Ok(None);
        }
        let input = self.assemble(at);
        if spec.disabled {
            let output = PortMap::from([(
                MAIN_PORT.to_owned(),
                input.get(MAIN_PORT).cloned().unwrap_or_default(),
            )]);
            self.settle_inline(
                at,
                seq,
                StepStatus::Success,
                &input,
                Some(output),
                Vec::new(),
            )
            .await?;
            return Ok(None);
        }
        if let Some(mock) = self.mocked(at).cloned() {
            let output = PortMap::from([(self.first_output(spec), mock)]);
            let logs = vec![LogEntry {
                level: LogLevel::Info,
                message: "Used the mock output instead of running the step.".to_owned(),
            }];
            self.settle_inline(at, seq, StepStatus::Success, &input, Some(output), logs)
                .await?;
            return Ok(None);
        }
        if self
            .shared
            .frame
            .services
            .registry
            .get(&spec.node_type, spec.type_version)
            .is_none()
        {
            let error = NodeError::new(
                "node_type_unknown",
                format!(
                    "The step type {} version {} is not available.",
                    spec.node_type, spec.type_version
                ),
            );
            let now = self.shared.frame.services.clock.now();
            let frame = &self.shared.frame;
            let record = StepRecord {
                node_id: spec.id.clone(),
                seq,
                status: StepStatus::Failed,
                attempts: 0,
                input: frame.redactor.ports(&input),
                output: None,
                error: Some(frame.redactor.error(&error)),
                logs: Vec::new(),
                started_at: Some(now),
                ended_at: Some(now),
            };
            save_and_announce(frame, record, None).await?;
            return Ok(Some(RunError {
                node_id: Some(spec.id.clone()),
                error,
            }));
        }
        match self.spawn_step(at, seq, input, StepMode::Execute, 0, None) {
            None => Ok(None),
            Some(End::Failed(run_error)) => Ok(Some(run_error)),
            Some(_) => Ok(None),
        }
    }

    /// Saves and announces a step that never runs, then settles its edges.
    async fn settle_inline(
        &mut self,
        at: usize,
        seq: u64,
        status: StepStatus,
        input: &PortMap,
        output: Option<PortMap>,
        logs: Vec<LogEntry>,
    ) -> Result<(), StoreError> {
        let frame = Arc::clone(&self.shared.frame);
        let now = frame.services.clock.now();
        let record = StepRecord {
            node_id: self.node_spec(at).id.clone(),
            seq,
            status,
            attempts: 0,
            input: frame.redactor.ports(input),
            output: output.as_ref().map(|o| frame.redactor.ports(o)),
            error: None,
            logs: logs.iter().map(|l| frame.redactor.entry(l)).collect(),
            started_at: (status != StepStatus::Skipped).then_some(now),
            ended_at: Some(now),
        };
        save_and_announce(&frame, record, None).await?;
        self.state[at] = NodeState::Done;
        match output {
            Some(output) => self.complete(at, seq, Arc::new(output)),
            None => self.propagate(at),
        }
        Ok(())
    }

    /// Records the output of a step and settles its edges.
    fn complete(&mut self, at: usize, seq: u64, output: Arc<PortMap>) {
        self.state[at] = NodeState::Done;
        let data = step_data(&output);
        if self.last.as_ref().is_none_or(|(last, _)| *last < seq) {
            self.last = Some((seq, data.items.to_vec()));
        }
        let id = self.node_spec(at).id.clone();
        self.steps.insert(id, data);
        self.outputs[at] = Some(output);
        self.propagate(at);
    }

    /// Settles the outgoing edges of a step that ended: each is delivered if the step
    /// has items on its output, and skipped otherwise. A step whose edges are all
    /// settled becomes ready.
    fn propagate(&mut self, at: usize) {
        self.state[at] = NodeState::Done;
        let targets = self.plan.nodes[at].outgoing.clone();
        for target in targets {
            self.waiting[target] -= 1;
            if self.waiting[target] == 0 {
                self.ready.insert(target);
            }
        }
    }
}

fn step_data(output: &PortMap) -> StepData {
    StepData {
        items: output
            .values()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .into(),
    }
}

fn storage_failure(error: StoreError) -> RunError {
    RunError {
        node_id: None,
        error: error.into(),
    }
}

/// Saves a finished or skipped step and then announces it.
async fn save_and_announce(
    frame: &RunFrame,
    record: StepRecord,
    duration_ms: Option<u64>,
) -> Result<(), StoreError> {
    frame
        .services
        .store
        .save_step(frame.run_id, record.clone())
        .await?;
    frame.emit(RunEventKind::StepFinished(step_summary(
        &record,
        duration_ms,
    )));
    Ok(())
}

fn step_summary(record: &StepRecord, duration_ms: Option<u64>) -> StepSummary {
    StepSummary {
        node_id: record.node_id.clone(),
        seq: record.seq,
        status: record.status,
        item_counts: record
            .output
            .iter()
            .flatten()
            .map(|(port, items)| (port.clone(), items.len()))
            .collect(),
        duration_ms,
        error: record.error.clone(),
    }
}

/// Whether a step attempt runs the step or continues a suspended step.
enum StepMode {
    Execute,
    Resume(Box<ResumeData>),
}

/// Everything a step task needs.
struct StepJob {
    shared: Arc<RunShared>,
    /// Plan index.
    at: usize,
    seq: u64,
    /// Index in the workflow.
    node_index: usize,
    node: Arc<dyn Node>,
    input: PortMap,
    steps: Arc<BTreeMap<String, StepData>>,
    token: CancellationToken,
    mode: StepMode,
    attempts_before: u32,
    started_at: Option<DateTime<Utc>>,
}

/// How one attempt ended.
enum Attempt {
    Output(PortMap),
    Error(NodeError),
    Cancelled,
    Suspended { request: SuspendRequest },
}

/// How the attempts of a step ended.
enum Outcome {
    Output(PortMap),
    Error(NodeError),
    Cancelled,
    Suspended {
        request: SuspendRequest,
        children: Vec<ironpipe_core::RunId>,
        token: ResumeToken,
    },
}

/// Runs a step, or resumes it, with its retries and saves every state it goes through.
async fn run_step(job: StepJob) -> StepDone {
    let StepJob {
        shared,
        at,
        seq,
        node_index,
        node,
        input,
        steps,
        token,
        mode,
        attempts_before,
        started_at,
    } = job;
    let frame = Arc::clone(&shared.frame);
    let workflow = Arc::clone(&frame.workflow);
    let spec = &workflow.nodes[node_index];
    let io = Arc::new(StepIo::new(Arc::clone(&frame), &spec.id));
    let items: Arc<[Item]> = input.values().flatten().cloned().collect::<Vec<_>>().into();
    let max_attempts = spec.retry.max_attempts.clamp(1, MAX_ATTEMPTS);
    let started_at = started_at.unwrap_or_else(|| frame.services.clock.now());
    let began = Instant::now();

    let record = |status: StepStatus,
                  attempts: u32,
                  output: Option<&PortMap>,
                  error: Option<&NodeError>,
                  ended: bool| StepRecord {
        node_id: spec.id.clone(),
        seq,
        status,
        attempts,
        input: frame.redactor.ports(&input),
        output: output.map(|o| frame.redactor.ports(o)),
        error: error.map(|e| frame.redactor.error(e)),
        logs: io.logs(),
        started_at: Some(started_at),
        ended_at: ended.then(|| frame.services.clock.now()),
    };

    let mut attempt = attempts_before;
    let outcome: Outcome;
    loop {
        attempt += 1;
        frame
            .services
            .store
            .save_step(
                frame.run_id,
                record(StepStatus::Running, attempt, None, None, false),
            )
            .await?;
        frame.emit(RunEventKind::StepStarted {
            node_id: spec.id.clone(),
            seq,
            attempt,
        });

        let attempt_token = token.child_token();
        let children: Arc<Mutex<Vec<ironpipe_core::RunId>>> = Arc::new(Mutex::new(Vec::new()));
        let resume: Arc<Mutex<Option<ResumeToken>>> = Arc::new(Mutex::new(None));
        let ctx = StepContext::new(
            Arc::clone(&shared),
            node_index,
            Arc::clone(&node),
            Arc::clone(&items),
            Arc::clone(&steps),
            Arc::clone(&io),
            attempt_token.clone(),
            Arc::clone(&children),
            Arc::clone(&resume),
        );
        let result = run_attempt(
            &*node,
            &ctx,
            input.clone(),
            spec.timeout_ms,
            &io,
            &token,
            &mode,
        )
        .await;
        // Stops anything the step left behind that watches its token.
        attempt_token.cancel();
        io.flush_text();

        match result {
            Attempt::Output(output) => {
                outcome = Outcome::Output(output);
                break;
            }
            Attempt::Cancelled => {
                outcome = Outcome::Cancelled;
                break;
            }
            Attempt::Suspended { request } => {
                let children =
                    std::mem::take(&mut *children.lock().unwrap_or_else(PoisonError::into_inner));
                let token = resume
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
                    .unwrap_or_else(ResumeToken::generate);
                outcome = Outcome::Suspended {
                    request,
                    children,
                    token,
                };
                break;
            }
            Attempt::Error(error) => {
                if token.is_cancelled() {
                    outcome = Outcome::Cancelled;
                    break;
                }
                if !error.retryable || attempt >= max_attempts {
                    outcome = Outcome::Error(error);
                    break;
                }
                let delay = backoff_delay(&spec.retry, attempt, &error);
                io.log(
                    LogLevel::Warn,
                    &format!(
                        "Attempt {attempt} of {max_attempts} failed: {}. Trying again in {} ms.",
                        error.message,
                        delay.as_millis()
                    ),
                );
                tokio::select! {
                    biased;
                    () = token.cancelled() => {
                        outcome = Outcome::Cancelled;
                        break;
                    }
                    () = tokio::time::sleep(delay) => {}
                }
            }
        }
    }

    let duration_ms = Some(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
    let result = match outcome {
        Outcome::Output(mut output) => {
            if spec.always_output && output.values().all(Vec::is_empty) {
                let port = node
                    .outputs(&spec.params)
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| MAIN_PORT.to_owned());
                output.insert(port, vec![Item::default()]);
            }
            let saved = record(StepStatus::Success, attempt, Some(&output), None, true);
            save_and_announce(&frame, saved, duration_ms).await?;
            StepResult::Finished(Arc::new(output))
        }
        Outcome::Error(error) => match spec.on_error {
            OnError::Stop => {
                let saved = record(StepStatus::Failed, attempt, None, Some(&error), true);
                save_and_announce(&frame, saved, duration_ms).await?;
                StepResult::Failed(error)
            }
            OnError::Continue | OnError::ErrorOutput => {
                let output = failure_output(spec, &*node, &input, &error);
                let saved = record(
                    StepStatus::Failed,
                    attempt,
                    Some(&output),
                    Some(&error),
                    true,
                );
                save_and_announce(&frame, saved, duration_ms).await?;
                StepResult::Finished(Arc::new(output))
            }
        },
        Outcome::Cancelled => {
            let saved = record(StepStatus::Cancelled, attempt, None, None, true);
            save_and_announce(&frame, saved, duration_ms).await?;
            StepResult::Cancelled
        }
        Outcome::Suspended {
            request,
            children,
            token: resume_token,
        } => {
            if token.is_cancelled() {
                let saved = record(StepStatus::Cancelled, attempt, None, None, true);
                save_and_announce(&frame, saved, duration_ms).await?;
                return Ok((at, seq, StepResult::Cancelled));
            }
            let id = SuspensionId::new();
            let now = frame.services.clock.now();
            let suspension = suspend::build_suspension(
                id,
                frame.run_id,
                &spec.id,
                &request,
                resume_token.hash,
                children,
                frame.redactor.value(&request.page),
                now,
            );
            let waiting = record(StepStatus::Waiting, attempt, None, None, false);
            match frame
                .services
                .store
                .create_suspension(suspension.clone(), waiting.clone())
                .await
            {
                Ok(()) => {}
                Err(StoreError::Conflict(_)) => {
                    let _ = save_and_announce(
                        &frame,
                        record(StepStatus::Cancelled, attempt, None, None, true),
                        duration_ms,
                    )
                    .await;
                    return Ok((at, seq, StepResult::Cancelled));
                }
                Err(error) => return Err(error),
            }
            frame.emit(RunEventKind::StepFinished(step_summary(
                &waiting,
                duration_ms,
            )));
            if !suspension.child_run_ids.is_empty()
                && let Some(inner) = frame.inner_arc()
            {
                let job = PendingStart {
                    node_id: spec.id.clone(),
                    seq,
                    input: frame.redactor.ports(&input),
                    attempts: attempt,
                    started_at: Some(started_at),
                    mode: StartMode::Resume {
                        data: ResumeData::Timer,
                    },
                };
                crate::subworkflow::resume_if_children_finished(
                    &inner,
                    frame.run_id,
                    &suspension,
                    job,
                )
                .await;
            }
            StepResult::Suspended
        }
    };
    Ok((at, seq, result))
}

/// Runs one attempt under the step's timeout, stopping it when the run says so, and
/// turns a panic into an error.
#[allow(clippy::too_many_arguments)]
async fn run_attempt(
    node: &dyn Node,
    ctx: &StepContext,
    input: PortMap,
    timeout_ms: u64,
    io: &StepIo,
    token: &CancellationToken,
    mode: &StepMode,
) -> Attempt {
    let guarded = async {
        let executed = async {
            match mode {
                StepMode::Execute => node.execute(ctx, input).await,
                StepMode::Resume(data) => node.resume(ctx, input, (**data).clone()).await,
            }
        };
        match AssertUnwindSafe(executed).catch_unwind().await {
            Ok(Ok(NodeOutcome::Output(output))) => Attempt::Output(output),
            Ok(Ok(NodeOutcome::Suspend(request))) => Attempt::Suspended { request },
            Ok(Err(error)) => Attempt::Error(error),
            Err(payload) => {
                let message = payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "no message".to_owned());
                io.log(LogLevel::Error, &format!("The step panicked: {message}"));
                Attempt::Error(NodeError::new(
                    "panic",
                    "The step stopped because of an internal error.",
                ))
            }
        }
    };
    let limited = async {
        if timeout_ms == 0 {
            return guarded.await;
        }
        match tokio::time::timeout(Duration::from_millis(timeout_ms), guarded).await {
            Ok(attempt) => attempt,
            Err(_) => {
                // Unlike a failed request, a step that ran out of time is not repeated
                // on its own: it may have done part of its work.
                Attempt::Error(NodeError::new(
                    "timeout",
                    format!("The step did not finish within {timeout_ms} ms."),
                ))
            }
        }
    };
    tokio::select! {
        biased;
        () = token.cancelled() => Attempt::Cancelled,
        attempt = limited => attempt,
    }
}

/// The wait before the next attempt, after `attempt` attempts failed with `error`.
fn backoff_delay(retry: &Retry, attempt: u32, error: &NodeError) -> Duration {
    let base = Duration::from_millis(retry.delay_ms);
    let planned = match retry.backoff {
        ironpipe_core::Backoff::Fixed => base,
        ironpipe_core::Backoff::Exponential => {
            base.saturating_mul(1u32.checked_shl(attempt - 1).unwrap_or(u32::MAX))
        }
    };
    planned
        .max(error.retry_after.unwrap_or_default())
        .min(MAX_BACKOFF)
}

/// The output of a failed step whose error is handled: its input items with an `error`
/// field, on the first output for `continue` and on `error` for `error_output`.
fn failure_output(spec: &NodeSpec, node: &dyn Node, input: &PortMap, error: &NodeError) -> PortMap {
    let port = match spec.on_error {
        OnError::ErrorOutput => Some(ERROR_PORT.to_owned()),
        OnError::Continue => node.outputs(&spec.params).into_iter().next(),
        OnError::Stop => None,
    };
    let Some(port) = port else {
        return PortMap::new();
    };
    let mut details = json!({ "code": error.code, "message": error.message });
    if let (Some(extra), Value::Object(map)) = (&error.details, &mut details) {
        map.insert("details".to_owned(), extra.clone());
    }
    let mut items: Vec<Item> = input
        .values()
        .flatten()
        .map(|item| {
            let mut json = item.json.clone();
            json.insert("error".to_owned(), details.clone());
            Item::new(json)
        })
        .collect();
    if items.is_empty() {
        let mut json = JsonMap::new();
        json.insert("error".to_owned(), details);
        items.push(Item::new(json));
    }
    PortMap::from([(port, items)])
}

#[cfg(test)]
mod tests {
    use ironpipe_core::Backoff;

    use super::*;

    fn retry(backoff: Backoff) -> Retry {
        Retry {
            max_attempts: 5,
            delay_ms: 100,
            backoff,
        }
    }

    #[test]
    fn fixed_backoff_waits_the_same_every_time() {
        let error = NodeError::new("x", "y");
        let r = retry(Backoff::Fixed);
        assert_eq!(backoff_delay(&r, 1, &error), Duration::from_millis(100));
        assert_eq!(backoff_delay(&r, 4, &error), Duration::from_millis(100));
    }

    #[test]
    fn exponential_backoff_doubles_and_is_capped() {
        let error = NodeError::new("x", "y");
        let r = retry(Backoff::Exponential);
        assert_eq!(backoff_delay(&r, 1, &error), Duration::from_millis(100));
        assert_eq!(backoff_delay(&r, 3, &error), Duration::from_millis(400));
        assert_eq!(backoff_delay(&r, 40, &error), MAX_BACKOFF);
    }

    #[test]
    fn the_other_side_can_ask_for_a_longer_wait() {
        let error = NodeError::new("x", "y").with_retry_after(Duration::from_secs(5));
        assert_eq!(
            backoff_delay(&retry(Backoff::Fixed), 1, &error),
            Duration::from_secs(5)
        );
    }
}
