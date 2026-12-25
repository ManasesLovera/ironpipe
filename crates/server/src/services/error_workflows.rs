//! The `error_workflows` background service.
//!
//! The service watches failed runs that were started by a published trigger. For each
//! failed run whose workflow names an `error_workflow`, it starts that published
//! workflow once with [`RunMode::Error`], using the dedupe key `error:<run id>` so a
//! restart never starts a second error run for the same failure.
//!
//! Manual runs, cancelled runs, and failures of an error workflow itself never start
//! another error workflow, so error workflows cannot loop. Repeated failures of one
//! workflow are throttled: at most [`THROTTLE_LIMIT`] error runs start in a rolling
//! [`THROTTLE_WINDOW_MS`] window, and skipped failures are counted and passed to the
//! next error run as `skipped_failures`.

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    time::Duration,
};

use chrono::{DateTime, Utc};
use ironpipe_core::{
    EngineError, Item, JsonMap, RunError, RunId, RunLauncher, RunMode, RunRequest, RunStatus,
    VersionId, Workflow, WorkflowId,
    store::{RunFilter, RunState, RunSummary, StoreError},
};
use serde_json::{Value, json};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::state::AppState;

/// How often failed runs are checked.
const POLL_INTERVAL: Duration = Duration::from_millis(100);
/// Runs read per page while listing failed runs.
const PAGE_LIMIT: u32 = 200;
/// Most error workflow runs started for one workflow inside [`THROTTLE_WINDOW_MS`].
const THROTTLE_LIMIT: usize = 5;
/// Length of the rolling window that limits repeated error notifications.
const THROTTLE_WINDOW_MS: i64 = 10 * 60 * 1000;
/// Prefix of the dedupe key of error runs.
const DEDUPE_PREFIX: &str = "error:";

/// Spawns the service's tasks. They must end when `shutdown` is cancelled.
pub(crate) fn start(state: &AppState, tasks: &mut JoinSet<()>, shutdown: &CancellationToken) {
    let state = state.clone();
    let shutdown = shutdown.clone();
    tasks.spawn(async move {
        let mut service = ErrorWorkflows::default();
        let mut ticker = tokio::time::interval(POLL_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                _ = ticker.tick() => service.tick(&state).await,
            }
        }
    });
}

#[derive(Default)]
struct ErrorWorkflows {
    /// Failed runs already handled, so the store is not scanned for them again.
    seen: HashSet<RunId>,
    /// Recent error notifications and skipped counts by failing workflow.
    throttle: HashMap<WorkflowId, Throttle>,
}

#[derive(Default)]
struct Throttle {
    /// Times of error runs started inside the current window.
    recent: VecDeque<DateTime<Utc>>,
    /// Failures skipped since the last error run started.
    skipped: u64,
}

impl Throttle {
    fn prune(&mut self, now: DateTime<Utc>) {
        while let Some(&oldest) = self.recent.front() {
            if now.signed_duration_since(oldest).num_milliseconds() >= THROTTLE_WINDOW_MS {
                self.recent.pop_front();
            } else {
                break;
            }
        }
    }
}

struct Target {
    version_id: VersionId,
    definition: Workflow,
    trigger_node: String,
}

impl ErrorWorkflows {
    async fn tick(&mut self, state: &AppState) {
        let mut failed = Vec::new();
        let mut after = None;
        loop {
            let filter = RunFilter {
                statuses: vec![RunStatus::Failed],
                mode: Some(RunMode::Published),
                after,
                limit: PAGE_LIMIT,
                ..RunFilter::default()
            };
            let page = match state.store().list_runs(&filter).await {
                Ok(page) => page,
                Err(error) => {
                    tracing::warn!(%error, "could not list failed runs for error workflows");
                    return;
                }
            };
            for summary in page.runs {
                if !self.seen.contains(&summary.id) {
                    failed.push(summary);
                }
            }
            match page.next {
                Some(cursor) => after = Some(cursor),
                None => break,
            }
        }
        // Handle the oldest failure first, so throttling keeps the earliest ones.
        failed.sort_by_key(|summary| (summary.ended_at.unwrap_or(summary.created_at), summary.id));
        for summary in failed {
            self.handle(state, &summary).await;
        }
    }

    async fn handle(&mut self, state: &AppState, summary: &RunSummary) {
        let run_id = summary.id;
        if self.seen.contains(&run_id) {
            return;
        }
        let stored = match state.store().load_run(run_id).await {
            Ok(Some(stored)) => stored,
            Ok(None) => {
                self.seen.insert(run_id);
                return;
            }
            Err(error) => {
                tracing::warn!(run = %run_id, %error, "could not read a failed run for its error workflow");
                return;
            }
        };
        let record = &stored.run;
        let run = &record.run;
        if record.status != RunStatus::Failed || run.mode != RunMode::Published {
            self.seen.insert(run_id);
            return;
        }
        let Some(target_id) = run.definition.settings.error_workflow else {
            self.seen.insert(run_id);
            return;
        };
        let target = match resolve_target(state, target_id).await {
            Ok(Some(target)) => target,
            Ok(None) => {
                tracing::warn!(
                    run = %run_id,
                    workflow = %target_id,
                    "the error workflow is missing, unpublished, or has no Error trigger, so it was not started"
                );
                self.seen.insert(run_id);
                return;
            }
            Err(error) => {
                tracing::warn!(
                    run = %run_id,
                    workflow = %target_id,
                    %error,
                    "could not read the error workflow"
                );
                return;
            }
        };

        let now = state.clock().now();
        let (allowed, skipped) = {
            let throttle = self.throttle.entry(run.workflow_id).or_default();
            throttle.prune(now);
            if throttle.recent.len() >= THROTTLE_LIMIT {
                throttle.skipped = throttle.skipped.saturating_add(1);
                (false, throttle.skipped)
            } else {
                (true, throttle.skipped)
            }
        };
        if !allowed {
            tracing::warn!(
                run = %run_id,
                workflow = %run.workflow_id,
                skipped,
                "too many failures of this workflow; the error workflow was not started"
            );
            self.seen.insert(run_id);
            return;
        }

        let payload = error_payload(state, &stored, run_id, skipped);
        let request = RunRequest {
            run_id: RunId::new(),
            workflow_id: target_id,
            version_id: Some(target.version_id),
            definition: target.definition,
            trigger_node: target.trigger_node,
            mode: RunMode::Error,
            input: vec![Item::new(payload)],
            target_node: None,
            parent: None,
            reuse: BTreeMap::new(),
            dedupe_key: Some(format!("{DEDUPE_PREFIX}{run_id}")),
        };
        match state.engine().start(request).await {
            Ok(handle) => {
                drop(handle);
                let throttle = self.throttle.entry(run.workflow_id).or_default();
                throttle.recent.push_back(now);
                throttle.skipped = 0;
                self.seen.insert(run_id);
            }
            Err(EngineError::Conflict(_)) => {
                // The same dedupe key was already stored, such as before a restart.
                self.seen.insert(run_id);
            }
            Err(EngineError::ShuttingDown) => {
                // Leave the run unseen so it is handled after the next start.
            }
            Err(error) => {
                tracing::warn!(
                    run = %run_id,
                    workflow = %target_id,
                    %error,
                    "could not start the error workflow"
                );
                self.seen.insert(run_id);
            }
        }
    }
}

async fn resolve_target(state: &AppState, id: WorkflowId) -> Result<Option<Target>, StoreError> {
    let Some(record) = state.store().get_workflow(id).await? else {
        return Ok(None);
    };
    if record.archived {
        return Ok(None);
    }
    let Some(version_id) = record.published_version_id else {
        return Ok(None);
    };
    let Some(version) = state.store().get_version(version_id).await? else {
        return Ok(None);
    };
    let definition = version.definition;
    let Some(trigger_node) = definition
        .nodes
        .iter()
        .find(|spec| spec.node_type == "trigger.error")
        .map(|spec| spec.id.clone())
    else {
        return Ok(None);
    };
    Ok(Some(Target {
        version_id,
        definition,
        trigger_node,
    }))
}

fn error_payload(state: &AppState, stored: &RunState, run_id: RunId, skipped: u64) -> JsonMap {
    let record = &stored.run;
    let run = &record.run;
    let time = record.ended_at.unwrap_or(run.created_at);
    let public_url = state.config().public_url.as_str().trim_end_matches('/');
    let link = format!("{public_url}/runs/{run_id}");
    let (failed_step, message, code) = match &record.error {
        Some(RunError { node_id, error }) => (
            node_id.clone().map(Value::String).unwrap_or(Value::Null),
            error.message.clone(),
            error.code.clone(),
        ),
        None => (
            Value::Null,
            "The run failed.".to_owned(),
            "failed".to_owned(),
        ),
    };
    let mut map = JsonMap::new();
    map.insert(
        "workflow".to_owned(),
        json!({
            "id": run.workflow_id.to_string(),
            "name": run.definition.name,
        }),
    );
    map.insert("run_id".to_owned(), Value::String(run_id.to_string()));
    map.insert("run_url".to_owned(), Value::String(link));
    map.insert("failed_step".to_owned(), failed_step);
    map.insert("message".to_owned(), Value::String(message));
    map.insert("error_code".to_owned(), Value::String(code));
    map.insert("time".to_owned(), Value::String(time.to_rfc3339()));
    map.insert("skipped_failures".to_owned(), json!(skipped));
    map
}
