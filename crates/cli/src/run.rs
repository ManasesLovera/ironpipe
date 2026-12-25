//! The `run` command: validates and runs a workflow file offline.

use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use ironpipe_core::testkit::MemoryStore;
use ironpipe_core::{
    Clock, Credential, CredentialError, CredentialId, CredentialResolver, EngineError, Issue, Item,
    LogLevel, NodeGroup, NodeRegistry, NodeSpec, RunEvent, RunEventKind, RunHandle, RunId,
    RunLauncher, RunMode, RunRequest, RunResult, RunStatus, SaveRuns, ScriptEngine, Secret,
    StepStatus, SystemClock, Workflow, WorkflowId, async_trait,
    store::{RunState, Store},
    validate as validate_workflow,
};
use ironpipe_engine::{Engine, EngineConfig, EngineDeps};
use ironpipe_script::QuickJsEngine;
use ironpipe_store::SqliteStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;

use crate::{
    args::RunArgs,
    nodes,
    output::{
        self, CommandFailure, EXIT_CANCELLED, EXIT_LOCAL_ERROR, EXIT_RUN_FAILED, EXIT_SUCCESS,
        ErrorReport, RunOutput, RunReport, RunStatusLabel, StepReport,
    },
    validate::read_workflow,
};

/// Environment variables with this prefix hold offline credentials.
const CREDENTIAL_ENV_PREFIX: &str = "IRONPIPE_CREDENTIAL_";
/// Environment variable holding a credentials file path.
const CREDENTIALS_FILE_ENV: &str = "IRONPIPE_CREDENTIALS_FILE";

/// Listens for Ctrl+C. On Unix the OS handler is installed when this is created.
struct Interrupt {
    #[cfg(unix)]
    signal: tokio::signal::unix::Signal,
    #[cfg(not(unix))]
    ctrl_c: std::pin::Pin<Box<dyn std::future::Future<Output = std::io::Result<()>> + Send>>,
}

impl Interrupt {
    fn new() -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                .map(|signal| Self { signal })
        }
        #[cfg(not(unix))]
        {
            Ok(Self {
                ctrl_c: Box::pin(tokio::signal::ctrl_c()),
            })
        }
    }

    async fn wait(&mut self) {
        #[cfg(unix)]
        {
            let _ = self.signal.recv().await;
        }
        #[cfg(not(unix))]
        {
            let _ = (&mut self.ctrl_c).await;
        }
    }
}

async fn wait_interrupt(interrupt: &mut Option<Interrupt>) {
    match interrupt {
        Some(interrupt) => interrupt.wait().await,
        None => std::future::pending().await,
    }
}

/// Runs `ironpipe run`.
pub(crate) fn run(args: RunArgs) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            output::stderr_line(format!("error: could not start the async runtime: {error}"));
            return ExitCode::from(EXIT_LOCAL_ERROR);
        }
    };
    runtime.block_on(run_command(args))
}

/// Validates the file and starts the engine on the async runtime.
async fn run_command(args: RunArgs) -> ExitCode {
    let mut interrupt = match Interrupt::new() {
        Ok(interrupt) => Some(interrupt),
        Err(error) => {
            output::stderr_line(format!("warning: could not listen for Ctrl+C: {error}"));
            None
        }
    };
    let mut workflow = match read_workflow(&args.file) {
        Ok(workflow) => workflow,
        Err(issue) => {
            return emit_failure(
                &args,
                CommandFailure::invalid(
                    "The workflow file could not be loaded. Fix the problem and try again.",
                    vec![issue],
                ),
            );
        }
    };
    if let Some(timeout) = args.timeout {
        workflow.settings.timeout_ms = timeout;
    }

    let registry = nodes::registry();
    let report = validate_workflow(&workflow, &registry);
    if report.errors.is_empty() {
        let trigger = match select_trigger(&workflow, &registry, args.trigger.as_deref()) {
            Ok(trigger) => trigger,
            Err(failure) => return emit_failure(&args, *failure),
        };
        let trigger_id = trigger.id.clone();
        let found = blockers(&workflow, &trigger_id);
        if let Some(blocker) = found.first() {
            return emit_failure(&args, blocker_failure(blocker));
        }
        return execute(&args, workflow, registry, trigger_id, &mut interrupt).await;
    }

    // A step that waits or needs the server is not registered yet (tasks 20 and 24).
    // If the only validation problem is its unknown type, say what it needs instead.
    if let Ok(trigger) = select_trigger(&workflow, &registry, args.trigger.as_deref()) {
        let found = blockers(&workflow, &trigger.id);
        if !found.is_empty() {
            let ids: HashSet<&str> = found
                .iter()
                .map(|blocker| blocker.node_id.as_str())
                .collect();
            let only_unknown = report.errors.iter().all(|issue| {
                issue.node_id.as_deref().is_some_and(|id| ids.contains(id))
                    && issue.message.starts_with("Unknown step type")
            });
            if only_unknown {
                return emit_failure(&args, blocker_failure(&found[0]));
            }
        }
    }
    let count = report.errors.len();
    let message = if count == 1 {
        "The workflow has 1 problem. Fix it and try again.".to_owned()
    } else {
        format!("The workflow has {count} problems. Fix them and try again.")
    };
    emit_failure(&args, CommandFailure::invalid(message, report.errors))
}

/// Starts the engine and runs the workflow to completion.
async fn execute(
    args: &RunArgs,
    workflow: Workflow,
    registry: NodeRegistry,
    trigger_id: String,
    interrupt: &mut Option<Interrupt>,
) -> ExitCode {
    let original_save_runs = workflow.settings.save_runs;
    let mut workflow = workflow;
    // Offline runs always keep the finished run long enough to read the final step
    // state from the store, even when the workflow itself discards runs at the end.
    workflow.settings.save_runs = SaveRuns::All;
    let workflow = Arc::new(workflow);
    let items = match parse_input(args.input.as_deref()) {
        Ok(items) => items,
        Err(message) => return emit_failure(args, CommandFailure::usage(message)),
    };

    let credentials: Arc<dyn CredentialResolver> =
        match OfflineCredentials::load(args.credentials.as_deref()) {
            Ok(credentials) => Arc::new(credentials),
            Err(message) => {
                return emit_failure(args, CommandFailure::local("credentials_error", message));
            }
        };

    let store: Arc<dyn Store> = match &args.data_dir {
        Some(dir) => {
            let path = dir.join("ironpipe.db");
            match SqliteStore::open(&path).await {
                Ok(store) => Arc::new(store),
                Err(error) => {
                    return emit_failure(
                        args,
                        CommandFailure::local(
                            "database_error",
                            format!("Could not open the database at {}: {error}", path.display()),
                        ),
                    );
                }
            }
        }
        None => Arc::new(MemoryStore::new()),
    };

    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let script: Arc<dyn ScriptEngine> = Arc::new(QuickJsEngine::new());
    let http = match ironpipe_nodes::build_client(false) {
        Ok(client) => client,
        Err(error) => {
            return emit_failure(
                args,
                CommandFailure::local(
                    "http_client_error",
                    format!("Could not create the HTTP client: {error}"),
                ),
            );
        }
    };

    let workflow_id = WorkflowId::new();
    if let Err(error) = store
        .create_workflow(workflow_id, (*workflow).clone(), SystemClock.now())
        .await
    {
        return emit_failure(
            args,
            CommandFailure::local(
                "database_error",
                format!("Could not store the workflow: {error}"),
            ),
        );
    }

    let engine = Engine::new(
        EngineDeps {
            clock,
            store: Arc::clone(&store),
            script,
            registry: Arc::new(registry),
            credentials,
            http,
        },
        EngineConfig::default(),
    );

    let run_id = RunId::new();
    let events = engine.subscribe(run_id);
    let request = RunRequest {
        run_id,
        workflow_id,
        version_id: None,
        definition: (*workflow).clone(),
        trigger_node: trigger_id,
        mode: RunMode::Manual,
        input: items,
        target_node: None,
        reuse: BTreeMap::new(),
        parent: None,
        dedupe_key: None,
    };

    let started = Instant::now();
    let handle = match engine.start(request).await {
        Ok(handle) => handle,
        Err(error) => return emit_failure(args, start_failure(error)),
    };
    let RunHandle {
        run_id,
        result,
        response,
    } = handle;
    drop(response);
    let mut result = result;

    let collected: Arc<Mutex<BTreeMap<u64, StepReport>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let (lines_tx, mut lines_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (waiting_tx, mut waiting_rx) = tokio::sync::watch::channel(false);
    let workflow_for_events = Arc::clone(&workflow);
    let steps_for_events = Arc::clone(&collected);
    let store_for_events = Arc::clone(&store);
    let human = !args.json;
    let mut collector_task = tokio::spawn(async move {
        let collector = Collector::new(workflow_for_events, human, steps_for_events);
        let mut events = events;
        let mut lagged = false;
        let mut resync = tokio::time::interval(Duration::from_millis(100));
        resync.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        resync.tick().await;
        loop {
            tokio::select! {
                event = events.recv() => match event {
                    Ok(event) => {
                        if matches!(event.kind, RunEventKind::RunWaiting) {
                            let _ = waiting_tx.send(true);
                        }
                        for line in collector.apply(event) {
                            let _ = lines_tx.send(line);
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        lagged = true;
                        if store_waiting(&*store_for_events, run_id).await {
                            let _ = waiting_tx.send(true);
                        }
                    }
                    Err(RecvError::Closed) => break,
                },
                _ = resync.tick(), if lagged => {
                    if store_waiting(&*store_for_events, run_id).await {
                        let _ = waiting_tx.send(true);
                    }
                }
            }
        }
    });

    let mut cancel_requested = false;
    let mut lines_closed = false;
    let mut waiting_closed = false;

    enum LoopEnd {
        Result(Result<RunResult, EngineError>),
        Waiting(Option<RunResult>),
    }

    let end = loop {
        tokio::select! {
            biased;
            finished = result.as_mut() => break LoopEnd::Result(finished),
            line = lines_rx.recv(), if !lines_closed => match line {
                Some(line) => output::stderr_line(line),
                None => lines_closed = true,
            },
            changed = waiting_rx.changed(), if !waiting_closed => match changed {
                Ok(()) => {
                    if *waiting_rx.borrow() {
                        let _ = engine.cancel(run_id).await;
                        let timed = tokio::time::timeout(
                            Duration::from_secs(2),
                            result.as_mut(),
                        )
                        .await;
                        break LoopEnd::Waiting(timed.ok().and_then(Result::ok));
                    }
                }
                Err(_) => waiting_closed = true,
            },
            _ = wait_interrupt(interrupt), if !cancel_requested => {
                cancel_requested = true;
                if !args.json {
                    output::stderr_line(format!("Cancelling run {run_id}..."));
                }
                if let Err(error) = engine.cancel(run_id).await {
                    output::stderr_line(format!(
                        "warning: could not cancel run {run_id}: {error}"
                    ));
                }
            }
        }
    };

    if tokio::time::timeout(Duration::from_secs(1), &mut collector_task)
        .await
        .is_err()
    {
        collector_task.abort();
    }
    while let Ok(line) = lines_rx.try_recv() {
        output::stderr_line(line);
    }

    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let steps = final_steps(&store, run_id, &workflow, &collected).await;
    match end {
        LoopEnd::Waiting(inner) => {
            let (status, output, error) = match inner {
                Some(finished) => (
                    finished.status,
                    items_to_values(&finished.output),
                    finished.error.as_ref().map(ErrorReport::from_run_error),
                ),
                None => (RunStatus::Cancelled, Vec::new(), None),
            };
            let report = RunReport {
                id: run_id.to_string(),
                status,
                duration_ms,
                output,
                steps,
                error,
            };
            discard_finished_run(&store, run_id, original_save_runs, status).await;
            let failure = CommandFailure {
                exit_code: EXIT_RUN_FAILED,
                status: RunStatusLabel::Failed,
                error: ErrorReport::new(
                    "needs_wait",
                    "The run is waiting for a resume or approval. Offline runs cannot wait; \
                     run this workflow with `ironpipe serve`.",
                ),
                run: Some(report),
            };
            emit_failure(args, failure)
        }
        LoopEnd::Result(Ok(finished)) => {
            let exit = match finished.status {
                RunStatus::Success => EXIT_SUCCESS,
                RunStatus::Failed => EXIT_RUN_FAILED,
                RunStatus::Cancelled => EXIT_CANCELLED,
                _ => EXIT_RUN_FAILED,
            };
            let label = match finished.status {
                RunStatus::Success => RunStatusLabel::Success,
                RunStatus::Failed => RunStatusLabel::Failed,
                RunStatus::Cancelled => RunStatusLabel::Cancelled,
                _ => RunStatusLabel::Failed,
            };
            let report = RunReport::from_result(&run_id.to_string(), &finished, steps, duration_ms);
            discard_finished_run(&store, run_id, original_save_runs, finished.status).await;
            if args.json {
                let document = RunOutput::new(label, exit, Some(report), None);
                return write_json(&document, exit);
            }
            if let Err(error) = write_items_stdout(&report.output) {
                output::stderr_line(format!("error: could not write the result: {error}"));
                return ExitCode::from(EXIT_LOCAL_ERROR);
            }
            output::stderr_line(format!(
                "Run {run_id}: {} in {duration_ms} ms.",
                finished.status.as_str()
            ));
            if let Some(error) = &finished.error {
                output::stderr_line(format!(
                    "error: {}: {}",
                    error.error.code, error.error.message
                ));
            }
            ExitCode::from(exit)
        }
        LoopEnd::Result(Err(error)) => emit_failure(args, start_failure(error)),
    }
}

async fn store_waiting(store: &dyn Store, run_id: RunId) -> bool {
    matches!(
        store.load_run(run_id).await,
        Ok(Some(state)) if state.run.status == RunStatus::Waiting
    )
}

async fn final_steps(
    store: &Arc<dyn Store>,
    run_id: RunId,
    workflow: &Workflow,
    collected: &Arc<Mutex<BTreeMap<u64, StepReport>>>,
) -> Vec<StepReport> {
    match store.load_run(run_id).await {
        Ok(Some(state)) => steps_from_state(workflow, &state),
        _ => {
            let steps = collected.lock().unwrap_or_else(PoisonError::into_inner);
            steps.values().cloned().collect()
        }
    }
}

fn steps_from_state(workflow: &Workflow, state: &RunState) -> Vec<StepReport> {
    state
        .steps
        .iter()
        .map(|step| {
            let (name, node_type) = step_meta(workflow, &step.node_id);
            let duration_ms = match (&step.started_at, &step.ended_at) {
                (Some(start), Some(end)) => Some(
                    u64::try_from(end.signed_duration_since(*start).num_milliseconds().max(0))
                        .unwrap_or(u64::MAX),
                ),
                _ => None,
            };
            let item_counts = step
                .output
                .as_ref()
                .map(|ports| {
                    ports
                        .iter()
                        .map(|(port, items)| (port.clone(), items.len()))
                        .collect()
                })
                .unwrap_or_default();
            let error = step.error.as_ref().map(|error| ErrorReport {
                code: error.code.clone(),
                message: error.message.clone(),
                node_id: Some(step.node_id.clone()),
                issues: Vec::new(),
            });
            StepReport {
                node_id: step.node_id.clone(),
                name,
                node_type,
                status: step.status,
                attempts: step.attempts,
                duration_ms,
                item_counts,
                error,
            }
        })
        .collect()
}

fn step_meta(workflow: &Workflow, node_id: &str) -> (String, String) {
    match workflow.nodes.iter().find(|spec| spec.id == node_id) {
        Some(spec) => (spec.name.clone(), spec.node_type.clone()),
        None => (node_id.to_owned(), String::new()),
    }
}

async fn discard_finished_run(
    store: &Arc<dyn Store>,
    run_id: RunId,
    setting: SaveRuns,
    status: RunStatus,
) {
    let discard = match setting {
        SaveRuns::All => false,
        SaveRuns::Failed => status != RunStatus::Failed,
        SaveRuns::None => true,
    };
    if discard && let Err(error) = store.delete_run(run_id).await {
        output::stderr_line(format!(
            "warning: could not delete the finished run: {error}"
        ));
    }
}

fn start_failure(error: EngineError) -> CommandFailure {
    match error {
        EngineError::Invalid { message, issues } => CommandFailure::invalid(message, issues),
        other => CommandFailure::local("engine_error", format!("The run could not start: {other}")),
    }
}

fn emit_failure(args: &RunArgs, failure: CommandFailure) -> ExitCode {
    let exit = failure.exit_code;
    if args.json {
        let document = RunOutput::new(failure.status, exit, failure.run, Some(failure.error));
        return write_json(&document, exit);
    }
    output::stderr_line(format!("error: {}", failure.error.message));
    for issue in &failure.error.issues {
        if issue.path == "." || issue.path.is_empty() {
            output::stderr_line(format!("  {}", issue.message));
        } else {
            output::stderr_line(format!("  {}: {}", issue.path, issue.message));
        }
    }
    ExitCode::from(exit)
}

fn write_json<T: Serialize>(document: &T, exit: u8) -> ExitCode {
    match output::json_document(document) {
        Ok(text) => match output::write_stdout(&text) {
            Ok(()) => ExitCode::from(exit),
            Err(error) => {
                output::stderr_line(format!("error: could not write the result: {error}"));
                ExitCode::from(EXIT_LOCAL_ERROR)
            }
        },
        Err(message) => {
            output::stderr_line(format!("error: {message}"));
            ExitCode::from(EXIT_LOCAL_ERROR)
        }
    }
}

fn items_to_values(items: &[Item]) -> Vec<Value> {
    items
        .iter()
        .map(|item| Value::Object(item.json.clone()))
        .collect()
}

fn write_items_stdout(items: &[Value]) -> Result<(), std::io::Error> {
    if items.is_empty() {
        return Ok(());
    }
    let mut text = String::new();
    for item in items {
        match serde_json::to_string(item) {
            Ok(line) => {
                text.push_str(&line);
                text.push('\n');
            }
            Err(error) => {
                return Err(std::io::Error::other(format!(
                    "Could not format an item: {error}"
                )));
            }
        }
    }
    output::write_stdout(&text)
}

fn parse_input(raw: Option<&str>) -> Result<Vec<Item>, String> {
    let Some(raw) = raw else {
        return Ok(vec![Item::default()]);
    };
    let text = if let Some(path) = raw.strip_prefix('@') {
        fs::read_to_string(path)
            .map_err(|error| format!("Could not read the input file {path:?}: {error}"))?
    } else {
        raw.to_owned()
    };
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("--input is not valid JSON: {error}"))?;
    match value {
        Value::Object(map) => Ok(vec![Item::new(map)]),
        Value::Array(values) => {
            let mut items = Vec::with_capacity(values.len());
            for (index, value) in values.into_iter().enumerate() {
                match value {
                    Value::Object(map) => items.push(Item::new(map)),
                    _ => {
                        return Err(format!(
                            "--input item {index} must be a JSON object, such as {{\"name\":\"Ada\"}}."
                        ));
                    }
                }
            }
            Ok(items)
        }
        _ => Err("--input must be a JSON object or an array of objects.".to_owned()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockerKind {
    Wait,
    Server,
}

#[derive(Debug, Clone)]
struct Blocker {
    node_id: String,
    kind: BlockerKind,
    message: String,
}

fn blocker_failure(blocker: &Blocker) -> CommandFailure {
    let code = match blocker.kind {
        BlockerKind::Wait => "needs_wait",
        BlockerKind::Server => "needs_server",
    };
    let mut failure = CommandFailure::unavailable(code, blocker.message.clone());
    failure.error.node_id = Some(blocker.node_id.clone());
    failure
}

fn is_trigger(registry: &NodeRegistry, spec: &NodeSpec) -> bool {
    registry
        .get(&spec.node_type, spec.type_version)
        .is_some_and(|node| node.descriptor().group == NodeGroup::Trigger)
}

fn select_trigger<'a>(
    workflow: &'a Workflow,
    registry: &NodeRegistry,
    requested: Option<&str>,
) -> Result<&'a NodeSpec, Box<CommandFailure>> {
    let triggers: Vec<&NodeSpec> = workflow
        .nodes
        .iter()
        .filter(|spec| is_trigger(registry, spec))
        .collect();

    if let Some(id) = requested {
        let Some(spec) = workflow.nodes.iter().find(|spec| spec.id == id) else {
            return Err(Box::new(CommandFailure::usage(format!(
                "The workflow has no step with the ID {id:?}. Pass --trigger with a trigger step ID."
            ))));
        };
        if !is_trigger(registry, spec) {
            return Err(Box::new(CommandFailure::usage(format!(
                "The step {id:?} is not a trigger. Pass --trigger with a trigger step ID."
            ))));
        }
        if spec.node_type != "trigger.manual" {
            let kind = registry
                .get(&spec.node_type, spec.type_version)
                .map_or_else(
                    || spec.node_type.clone(),
                    |node| node.descriptor().name.to_owned(),
                );
            return Err(Box::new(CommandFailure::unavailable(
                "needs_server",
                format!(
                    "The trigger {id:?} is a {kind} trigger. Offline runs start at a manual \
                     trigger; run this workflow with `ironpipe serve` to receive events."
                ),
            )));
        }
        return Ok(spec);
    }

    let manuals: Vec<&NodeSpec> = triggers
        .iter()
        .copied()
        .filter(|spec| spec.node_type == "trigger.manual")
        .collect();
    match manuals.as_slice() {
        [only] => Ok(only),
        [] if triggers.is_empty() => Err(Box::new(CommandFailure::invalid(
            "The workflow has no trigger to start it.",
            vec![Issue {
                path: "nodes".into(),
                node_id: None,
                message: "Add a manual trigger to start the workflow offline.".into(),
            }],
        ))),
        [] => {
            let list = triggers
                .iter()
                .map(|spec| format!("{} ({})", spec.id, spec.node_type))
                .collect::<Vec<_>>()
                .join(", ");
            Err(Box::new(CommandFailure::unavailable(
                "needs_server",
                format!(
                    "This workflow has no manual trigger. It starts only from {list}, which \
                     need the server. Add a manual trigger or run it with `ironpipe serve`."
                ),
            )))
        }
        many => {
            let ids = many
                .iter()
                .map(|spec| spec.id.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            Err(Box::new(CommandFailure::usage(format!(
                "The workflow has more than one manual trigger ({ids}). Pass --trigger <id> to choose one."
            ))))
        }
    }
}

/// Steps reachable from `trigger_id` that cannot run offline.
fn blockers(workflow: &Workflow, trigger_id: &str) -> Vec<Blocker> {
    let index: BTreeMap<&str, usize> = workflow
        .nodes
        .iter()
        .enumerate()
        .map(|(at, spec)| (spec.id.as_str(), at))
        .collect();
    let Some(&start) = index.get(trigger_id) else {
        return Vec::new();
    };
    let mut next: Vec<Vec<usize>> = vec![Vec::new(); workflow.nodes.len()];
    for edge in &workflow.edges {
        if let (Some(&from), Some(&to)) =
            (index.get(edge.from.as_str()), index.get(edge.to.as_str()))
        {
            next[from].push(to);
        }
    }
    let mut seen = vec![false; workflow.nodes.len()];
    seen[start] = true;
    let mut queue = VecDeque::from([start]);
    let mut blocked: Vec<(usize, Blocker)> = Vec::new();
    while let Some(at) = queue.pop_front() {
        let spec = &workflow.nodes[at];
        if !spec.disabled
            && spec.mock_output.is_none()
            && let Some(kind) = match spec.node_type.as_str() {
                "logic.wait" | "logic.approval" => Some(BlockerKind::Wait),
                "action.respond" | "action.run_workflow" => Some(BlockerKind::Server),
                _ => None,
            }
        {
            let message = match kind {
                BlockerKind::Wait => format!(
                    "Step {:?} ({}) waits to continue. Offline runs cannot wait for a resume or \
                     approval; run this workflow with `ironpipe serve`.",
                    spec.id, spec.name
                ),
                BlockerKind::Server if spec.node_type == "action.respond" => format!(
                    "Step {:?} ({}) responds to an HTTP request, which needs the server. Run this \
                     workflow with `ironpipe serve`.",
                    spec.id, spec.name
                ),
                BlockerKind::Server => format!(
                    "Step {:?} ({}) starts another workflow, which needs the server. Run this \
                     workflow with `ironpipe serve`.",
                    spec.id, spec.name
                ),
            };
            blocked.push((
                at,
                Blocker {
                    node_id: spec.id.clone(),
                    kind,
                    message,
                },
            ));
        }
        for &to in &next[at] {
            if !seen[to] {
                seen[to] = true;
                queue.push_back(to);
            }
        }
    }
    blocked.sort_by_key(|(at, _)| *at);
    blocked.into_iter().map(|(_, blocker)| blocker).collect()
}

/// Splits the part after `IRONPIPE_CREDENTIAL_` into the credential reference and field.
///
/// Known field names may contain underscores (`base_url`, `api_key`), so they are
/// matched as suffixes instead of splitting at the last underscore.
fn env_credential_key(rest: &str) -> Option<(String, &'static str)> {
    const FIELDS: [(&str, &str); 8] = [
        ("_BASE_URL", "base_url"),
        ("_API_KEY", "api_key"),
        ("_USERNAME", "username"),
        ("_PASSWORD", "password"),
        ("_VALUE", "value"),
        ("_TOKEN", "token"),
        ("_TYPE", "type"),
        ("_NAME", "name"),
    ];
    let upper = rest.to_ascii_uppercase();
    for (suffix, field) in FIELDS {
        if let Some(name) = upper.strip_suffix(suffix)
            && !name.is_empty()
        {
            return Some((name.to_owned(), field));
        }
    }
    None
}

#[derive(Default)]
struct EnvCredential {
    credential_type: Option<String>,
    fields: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileCredential {
    #[serde(rename = "type")]
    credential_type: String,
    #[serde(default)]
    fields: BTreeMap<String, String>,
}

struct OfflineCredential {
    credential_type: String,
    fields: BTreeMap<String, String>,
}

/// Credentials for offline runs, read from a JSON file and environment variables.
struct OfflineCredentials {
    credentials: BTreeMap<String, OfflineCredential>,
}

fn normalize_ref(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

impl OfflineCredentials {
    fn load(explicit_file: Option<&Path>) -> Result<Self, String> {
        let mut credentials: BTreeMap<String, OfflineCredential> = BTreeMap::new();

        let mut env_credentials: BTreeMap<String, EnvCredential> = BTreeMap::new();
        for (key_os, value_os) in std::env::vars_os() {
            let Some(key) = key_os.to_str() else {
                continue;
            };
            let Some(rest) = key.strip_prefix(CREDENTIAL_ENV_PREFIX) else {
                continue;
            };
            let Some((name, field)) = env_credential_key(rest) else {
                continue;
            };
            let value = value_os.into_string().map_err(|_| {
                format!(
                    "The environment variable {key} is not valid UTF-8. \
                     Set it to valid UTF-8 text."
                )
            })?;
            let entry = env_credentials.entry(name).or_default();
            if field == "type" {
                entry.credential_type = Some(value);
            } else {
                entry.fields.insert(field.to_owned(), value);
            }
        }
        for (name, entry) in env_credentials {
            let Some(credential_type) = entry.credential_type else {
                return Err(format!(
                    "The credential {name} is missing its type. Set \
                     IRONPIPE_CREDENTIAL_{name}_TYPE."
                ));
            };
            if credential_type.trim().is_empty() {
                return Err(format!(
                    "The credential {name} has an empty type. Set \
                     IRONPIPE_CREDENTIAL_{name}_TYPE to a credential type."
                ));
            }
            credentials.insert(
                name,
                OfflineCredential {
                    credential_type,
                    fields: entry.fields,
                },
            );
        }

        let file = match explicit_file {
            Some(path) => Some(PathBuf::from(path)),
            None => std::env::var_os(CREDENTIALS_FILE_ENV).map(PathBuf::from),
        };
        if let Some(path) = file {
            let text = fs::read_to_string(&path).map_err(|error| {
                format!(
                    "Could not read the credentials file {}: {error}. Check the path and permissions.",
                    path.display()
                )
            })?;
            let parsed: BTreeMap<String, FileCredential> =
                serde_json::from_str(&text).map_err(|error| {
                    format!(
                        "The credentials file {} is not valid at line {}, column {}. Use an \
                         object mapping each credential name to {{\"type\": \"...\", \
                         \"fields\": {{...}}}} with text values for fields.",
                        path.display(),
                        error.line(),
                        error.column()
                    )
                })?;
            for (name, entry) in parsed {
                if name.trim().is_empty() {
                    return Err(format!(
                        "The credentials file {} has an empty credential name.",
                        path.display()
                    ));
                }
                if entry.credential_type.trim().is_empty() {
                    return Err(format!(
                        "The credential {name:?} in {} has no type.",
                        path.display()
                    ));
                }
                credentials.insert(
                    name,
                    OfflineCredential {
                        credential_type: entry.credential_type,
                        fields: entry.fields,
                    },
                );
            }
        }

        Ok(Self { credentials })
    }
}

#[async_trait]
impl CredentialResolver for OfflineCredentials {
    async fn get(&self, id: &str) -> Result<Credential, CredentialError> {
        let normalized = normalize_ref(id);
        let entry = self
            .credentials
            .get(id)
            .or_else(|| self.credentials.get(&normalized))
            .ok_or_else(|| CredentialError::NotFound(id.to_owned()))?;
        Ok(Credential {
            id: CredentialId::new(),
            name: id.to_owned(),
            credential_type: entry.credential_type.clone(),
            fields: entry
                .fields
                .iter()
                .map(|(key, value)| (key.clone(), Secret::new(value.clone())))
                .collect(),
        })
    }
}

struct Collector {
    workflow: Arc<Workflow>,
    human: bool,
    steps: Arc<Mutex<BTreeMap<u64, StepReport>>>,
}

impl Collector {
    fn new(
        workflow: Arc<Workflow>,
        human: bool,
        steps: Arc<Mutex<BTreeMap<u64, StepReport>>>,
    ) -> Self {
        Self {
            workflow,
            human,
            steps,
        }
    }

    fn meta(&self, node_id: &str) -> (String, String) {
        step_meta(&self.workflow, node_id)
    }

    fn apply(&self, event: RunEvent) -> Vec<String> {
        let mut lines = Vec::new();
        let run_id = event.run_id;
        match event.kind {
            RunEventKind::RunStarted => {
                if self.human {
                    lines.push(format!("run {run_id}: started"));
                }
            }
            RunEventKind::StepStarted {
                node_id,
                seq,
                attempt,
            } => {
                let (name, node_type) = self.meta(&node_id);
                let mut steps = self.steps.lock().unwrap_or_else(PoisonError::into_inner);
                let entry = steps.entry(seq).or_insert_with(|| StepReport {
                    node_id: node_id.clone(),
                    name,
                    node_type,
                    status: StepStatus::Running,
                    attempts: 0,
                    duration_ms: None,
                    item_counts: BTreeMap::new(),
                    error: None,
                });
                entry.attempts = entry.attempts.max(attempt);
                drop(steps);
                if self.human {
                    lines.push(format!("step {node_id}: started (attempt {attempt})"));
                }
            }
            RunEventKind::StepFinished(summary) => {
                let (name, node_type) = self.meta(&summary.node_id);
                let error = summary.error.as_ref().map(|error| ErrorReport {
                    code: error.code.clone(),
                    message: error.message.clone(),
                    node_id: Some(summary.node_id.clone()),
                    issues: Vec::new(),
                });
                {
                    let mut steps = self.steps.lock().unwrap_or_else(PoisonError::into_inner);
                    let entry = steps.entry(summary.seq).or_insert_with(|| StepReport {
                        node_id: summary.node_id.clone(),
                        name,
                        node_type,
                        status: StepStatus::Running,
                        attempts: 0,
                        duration_ms: None,
                        item_counts: BTreeMap::new(),
                        error: None,
                    });
                    entry.status = summary.status;
                    entry.duration_ms = summary.duration_ms;
                    entry.item_counts = summary.item_counts.clone();
                    entry.error = error;
                }
                if self.human {
                    lines.push(finished_line(&summary));
                }
            }
            RunEventKind::StepLog { node_id, entry } => {
                lines.push(format!(
                    "[{node_id}] {}: {}",
                    level_label(entry.level),
                    entry.message
                ));
            }
            RunEventKind::StepText { .. } | RunEventKind::RunFinished { .. } => {}
            RunEventKind::RunWaiting => {
                if self.human {
                    lines.push(format!("run {run_id}: waiting"));
                }
            }
            RunEventKind::Snapshot { .. } => {}
        }
        lines
    }
}

fn finished_line(summary: &ironpipe_core::StepSummary) -> String {
    use std::fmt::Write as _;
    let mut line = format!("step {}: {}", summary.node_id, summary.status.as_str());
    if let Some(ms) = summary.duration_ms {
        let _ = write!(line, " in {ms} ms");
    }
    if !summary.item_counts.is_empty() {
        let counts = summary
            .item_counts
            .iter()
            .map(|(port, count)| format!("{port}={count}"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(line, " ({counts})");
    }
    if let Some(error) = &summary.error {
        let _ = write!(line, " - {}: {}", error.code, error.message);
    }
    line
}

fn level_label(level: LogLevel) -> &'static str {
    match level {
        LogLevel::Debug => "debug",
        LogLevel::Info => "info",
        LogLevel::Warn => "warn",
        LogLevel::Error => "error",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use ironpipe_core::NodeSpec;

    fn workflow_with(types: &[(&str, &str)]) -> Workflow {
        let mut workflow = Workflow::new("Test");
        for (id, node_type) in types {
            workflow.nodes.push(NodeSpec::new(*id, *node_type));
        }
        workflow
    }

    #[test]
    fn blocks_wait_and_server_steps_only_when_reachable_and_enabled() {
        let mut workflow = workflow_with(&[
            ("start", "trigger.manual"),
            ("wait", "logic.wait"),
            ("call", "action.respond"),
        ]);
        workflow.edges.push(ironpipe_core::Edge {
            from: "start".into(),
            output: "main".into(),
            to: "wait".into(),
            input: "main".into(),
        });
        let found = blockers(&workflow, "start");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, BlockerKind::Wait);

        workflow.nodes[1].disabled = true;
        let found = blockers(&workflow, "start");
        assert!(found.is_empty());

        workflow.nodes[1].disabled = false;
        workflow.nodes[2].mock_output = Some(Vec::new());
        workflow.edges.push(ironpipe_core::Edge {
            from: "start".into(),
            output: "main".into(),
            to: "call".into(),
            input: "main".into(),
        });
        let found = blockers(&workflow, "start");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].node_id, "wait");
    }

    #[test]
    fn parses_input_shapes() {
        assert_eq!(parse_input(None).unwrap().len(), 1);
        assert_eq!(parse_input(Some(r#"{"name":"Ada"}"#)).unwrap().len(), 1);
        assert_eq!(parse_input(Some(r#"[{"a":1},{"a":2}]"#)).unwrap().len(), 2);
        assert_eq!(parse_input(Some("[]")).unwrap().len(), 0);
        assert!(parse_input(Some("1")).is_err());
        assert!(parse_input(Some(r#"[1]"#)).is_err());
        assert!(parse_input(Some("{")).is_err());
    }
}
