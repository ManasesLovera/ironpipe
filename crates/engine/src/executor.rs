//! Step execution.
//!
//! One task per run owns all of the run's graph state and decides what happens next, so
//! nothing about readiness, joins, or the final status is ever decided by two tasks at
//! once. Steps run in their own tasks, at most [`MAX_PARALLEL_STEPS`] at a time, and
//! report back through a [`JoinSet`]. A step task saves its own record before and after
//! every attempt and sends the matching event afterwards.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    future::Future,
    panic::AssertUnwindSafe,
    pin::Pin,
    sync::{Arc, PoisonError},
    time::Duration,
};

use chrono_tz::Tz;
use futures_util::FutureExt;
use ironpipe_core::{
    ERROR_PORT, EngineError, Item, JsonMap, LogEntry, LogLevel, MAIN_PORT, Node, NodeError,
    NodeOutcome, NodeSpec, OnError, ParentRun, PortMap, Retry, RunError, RunEventKind, RunInfo,
    RunMode, RunResult, RunStatus, SaveRuns, StepData, StepStatus, StepSummary, VersionId,
    limits::{MAX_ATTEMPTS, MAX_PARALLEL_STEPS},
    store::{StepRecord, StoreError},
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
}

/// How the graph loop ended.
enum End {
    Completed,
    Failed(RunError),
    Cancelled,
    TimedOut,
}

/// Waits in the queue, then runs to the end.
pub(crate) async fn run(job: RunJob) {
    let RunJob {
        frame,
        spec,
        acquire,
    } = job;
    let permit = tokio::select! {
        biased;
        () = frame.user_cancel.cancelled() => {
            frame.finish(RunStatus::Cancelled, None, Vec::new()).await;
            return;
        }
        permit = acquire => match permit {
            Ok(permit) => permit,
            Err(_) => {
                // The engine is shutting down. The run stays queued for recovery.
                frame.report(Err(EngineError::ShuttingDown));
                return;
            }
        },
    };
    execute(frame, spec).await;
    // The slot is held until the run ended, and not a moment longer.
    drop(permit);
}

async fn execute(frame: Arc<RunFrame>, spec: RunSpec) {
    let services = Arc::clone(&frame.services);
    let started_at = services.clock.now();
    if let Err(error) = services
        .store
        .set_run_status(frame.run_id, RunStatus::Running, None, started_at)
        .await
    {
        frame.report(Err(EngineError::Store(error)));
        return;
    }
    frame.emit(RunEventKind::RunStarted);

    let vars = match services.store.list_variables().await {
        Ok(vars) => vars.into_iter().collect::<JsonMap>(),
        Err(error) => {
            let error = RunError {
                node_id: None,
                error: error.into(),
            };
            frame
                .finish(RunStatus::Failed, Some(error), Vec::new())
                .await;
            return;
        }
    };
    let settings = &frame.workflow.settings;
    let tz = settings.timezone.parse::<Tz>().unwrap_or_else(|_| {
        tracing::debug!(run = %frame.run_id, "unknown time zone, using UTC");
        Tz::UTC
    });
    let budget = (settings.timeout_ms > 0).then(|| Duration::from_millis(settings.timeout_ms));
    let info = RunInfo {
        run_id: frame.run_id,
        workflow_id: frame.workflow_id,
        workflow_name: frame.workflow.name.clone(),
        mode: spec.mode,
        trigger_node: spec.trigger_node.clone(),
        started_at,
        parent_run_id: spec.parent.as_ref().map(|p| p.run_id),
        depth: spec.parent.as_ref().map_or(0, |p| p.depth),
    };
    let shared = Arc::new(RunShared {
        abort: frame.user_cancel.child_token(),
        frame: Arc::clone(&frame),
        info,
        vars: Arc::new(vars),
        tz,
    });

    let mut driver = Driver::new(shared, spec);
    let end = driver.drive(budget).await;
    let output = driver.last_output();
    match end {
        End::Completed => frame.finish(RunStatus::Success, None, output).await,
        End::Failed(error) => frame.finish(RunStatus::Failed, Some(error), output).await,
        End::Cancelled => frame.finish(RunStatus::Cancelled, None, output).await,
        End::TimedOut => {
            let error = RunError {
                node_id: None,
                error: NodeError::new(
                    "run_timeout",
                    format!(
                        "The run took longer than {} ms and was stopped. Raise the timeout in the workflow settings.",
                        settings.timeout_ms
                    ),
                ),
            };
            frame.finish(RunStatus::Failed, Some(error), output).await;
        }
    }
}

impl RunFrame {
    /// Decides the final status, saves it, and then announces and reports it. A request
    /// to cancel that was accepted earlier always wins.
    pub(crate) async fn finish(
        &self,
        status: RunStatus,
        error: Option<RunError>,
        output: Vec<Item>,
    ) {
        let (status, error) = {
            let mut finalizing = self
                .finalizing
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *finalizing = true;
            if self.user_cancel.is_cancelled() {
                (RunStatus::Cancelled, None)
            } else {
                (status, error)
            }
        };
        let error = error.map(|run_error| RunError {
            node_id: run_error.node_id,
            error: self.redactor.error(&run_error.error),
        });
        let output = self.redactor.items(&output);
        let now = self.services.clock.now();
        match self
            .services
            .store
            .set_run_status(self.run_id, status, error.clone(), now)
            .await
        {
            Ok(()) => {}
            Err(StoreError::Conflict(_)) => {
                tracing::warn!(run = %self.run_id, "the run had already ended in the store");
            }
            Err(error) => {
                self.report(Err(EngineError::Store(error)));
                return;
            }
        }
        let discard = match self.workflow.settings.save_runs {
            SaveRuns::All => false,
            SaveRuns::Failed => status != RunStatus::Failed,
            SaveRuns::None => true,
        };
        if discard && let Err(error) = self.services.store.delete_run(self.run_id).await {
            tracing::warn!(run = %self.run_id, %error, "could not delete the finished run");
        }
        self.emit(RunEventKind::RunFinished {
            status,
            error: error.clone(),
        });
        self.report(Ok(RunResult {
            status,
            output,
            error,
        }));
    }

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
}

type StepDone = Result<(usize, u64, StepResult), StoreError>;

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
}

impl Driver {
    fn new(shared: Arc<RunShared>, spec: RunSpec) -> Self {
        let RunSpec {
            plan,
            input,
            reuse,
            mode,
            version_id,
            ..
        } = spec;
        let count = plan.nodes.len();
        let mut driver = Self {
            waiting: plan.nodes.iter().map(|n| n.incoming.len()).collect(),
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
        };
        for (at, node) in driver.plan.nodes.iter().enumerate() {
            if driver.waiting[at] == 0 && !node.reused {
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
        driver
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

    /// Runs the graph to its end, or until the run is cancelled or out of time.
    async fn drive(&mut self, budget: Option<Duration>) -> End {
        let timer = async {
            match budget {
                Some(budget) => tokio::time::sleep(budget).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(timer);
        let cancel = self.shared.frame.user_cancel.clone();
        let end = loop {
            match self.dispatch().await {
                Ok(None) => {}
                Ok(Some(error)) => break End::Failed(error),
                Err(error) => break End::Failed(storage_failure(error)),
            }
            if self.running.is_empty() {
                break self.settle();
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => break End::Cancelled,
                () = &mut timer => break End::TimedOut,
                joined = self.running.join_next_with_id() => {
                    if let Some(end) = joined.and_then(|joined| self.on_joined(joined)) {
                        break end;
                    }
                }
            }
        };
        if !matches!(end, End::Completed) {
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
    fn settle(&self) -> End {
        if self.state.iter().all(|s| *s == NodeState::Done) {
            return End::Completed;
        }
        // Validation rejects cycles, so this means a bug. Failing loudly beats hanging.
        tracing::error!(run = %self.shared.info.run_id, "the run graph got stuck");
        End::Failed(RunError {
            node_id: None,
            error: NodeError::new(
                "graph_stuck",
                "The run could not continue because the workflow graph is not valid.",
            ),
        })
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
        let Some(node) = self
            .shared
            .frame
            .services
            .registry
            .get(&spec.node_type, spec.type_version)
        else {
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
        };
        let handle = self.running.spawn(run_step(job));
        self.tasks.insert(handle.id(), at);
        Ok(None)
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
    frame.emit(RunEventKind::StepFinished(StepSummary {
        node_id: record.node_id,
        seq: record.seq,
        status: record.status,
        item_counts: record
            .output
            .iter()
            .flatten()
            .map(|(port, items)| (port.clone(), items.len()))
            .collect(),
        duration_ms,
        error: record.error,
    }));
    Ok(())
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
}

/// How one attempt ended.
enum Attempt {
    Output(PortMap),
    Error(NodeError),
    Cancelled,
}

/// Runs a step with its retries and saves every state it goes through.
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
    } = job;
    let frame = Arc::clone(&shared.frame);
    let workflow = Arc::clone(&frame.workflow);
    let spec = &workflow.nodes[node_index];
    let io = Arc::new(StepIo::new(Arc::clone(&frame), &spec.id));
    let items: Arc<[Item]> = input.values().flatten().cloned().collect::<Vec<_>>().into();
    let max_attempts = spec.retry.max_attempts.clamp(1, MAX_ATTEMPTS);
    let started_at = frame.services.clock.now();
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

    let mut attempt = 0;
    let end = loop {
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
        let ctx = StepContext::new(
            Arc::clone(&shared),
            node_index,
            Arc::clone(&node),
            Arc::clone(&items),
            Arc::clone(&steps),
            Arc::clone(&io),
            attempt_token.clone(),
        );
        let result = run_attempt(&*node, &ctx, input.clone(), spec.timeout_ms, &io, &token).await;
        // Stops anything the step left behind that watches its token.
        attempt_token.cancel();
        io.flush_text();

        match result {
            Attempt::Output(output) => break Attempt::Output(output),
            Attempt::Cancelled => break Attempt::Cancelled,
            Attempt::Error(error) => {
                if token.is_cancelled() {
                    break Attempt::Cancelled;
                }
                if !error.retryable || attempt >= max_attempts {
                    break Attempt::Error(error);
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
                    () = token.cancelled() => break Attempt::Cancelled,
                    () = tokio::time::sleep(delay) => {}
                }
            }
        }
    };

    let duration_ms = Some(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
    let result = match end {
        Attempt::Output(mut output) => {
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
        Attempt::Error(error) => match spec.on_error {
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
        Attempt::Cancelled => {
            let saved = record(StepStatus::Cancelled, attempt, None, None, true);
            save_and_announce(&frame, saved, duration_ms).await?;
            StepResult::Cancelled
        }
    };
    Ok((at, seq, result))
}

/// Runs one attempt under the step's timeout, stopping it when the run says so, and
/// turns a panic into an error.
async fn run_attempt(
    node: &dyn Node,
    ctx: &StepContext,
    input: PortMap,
    timeout_ms: u64,
    io: &StepIo,
    token: &CancellationToken,
) -> Attempt {
    let guarded = async {
        match AssertUnwindSafe(node.execute(ctx, input))
            .catch_unwind()
            .await
        {
            Ok(Ok(NodeOutcome::Output(output))) => Attempt::Output(output),
            Ok(Ok(NodeOutcome::Suspend(_))) => Attempt::Error(suspend_unavailable()),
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

// TASK 11 HOOK: replace this with saving a suspension (`SuspensionStore::create_suspension`)
// and ending the step as `waiting`. Until then a step that asks to wait fails.
fn suspend_unavailable() -> NodeError {
    NodeError::new(
        "suspend_unavailable",
        "This engine cannot pause a step to wait yet.",
    )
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
