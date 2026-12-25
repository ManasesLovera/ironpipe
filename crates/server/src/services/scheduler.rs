//! The `scheduler` background service.
//!
//! Runs published `trigger.schedule` triggers. The service keeps no polling
//! loop: it loads the active schedules, sleeps on the injected [`Clock`] until the
//! nearest fire time, and wakes early only when a workflow is published,
//! unpublished, or archived, or when the server stops.
//!
//! Each wake handles at most one fire per trigger: the latest due time not after
//! now. A time at most [`ON_TIME_GRACE_SECONDS`] late counts as on time and runs.
//! Later times follow the missed-run policy: `skip` saves the time without a run,
//! and `run_latest` starts one run for the latest missed time. With
//! `skip_if_running`, a fire is saved without a run while a previous run of the
//! trigger is still active.
//!
//! A fire time is saved together with its queued run by
//! [`ironpipe_core::store::ScheduleStore::fire`], so a restart neither repeats nor
//! loses a run. At startup the service asks the engine to recover interrupted runs,
//! which starts a queued run left behind by a crash. A scheduled run passes one
//! item whose JSON has `scheduled_at`, the fire time in RFC 3339.

use std::collections::{BTreeMap, HashMap};
use std::future::pending;
use std::sync::Arc;

use chrono::{DateTime, TimeDelta, Utc};
use ironpipe_core::{
    Item, JsonMap, RunId, RunLauncher, RunMode, RunRequest, RunStatus, VersionId,
    store::{NewRun, RunFilter, StoreError, TriggerFilter, TriggerKind, WorkflowVersion},
};
use ironpipe_triggers::schedule::{MissedRunPolicy, ON_TIME_GRACE_SECONDS, Schedule};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::state::AppState;

/// Delay before retrying a failed fire or schedule reload.
const RETRY_DELAY_SECONDS: i64 = 1;

/// A published schedule trigger that the service watches.
struct Entry {
    workflow_id: ironpipe_core::WorkflowId,
    version: Arc<WorkflowVersion>,
    node_id: String,
    schedule: Schedule,
    /// Publish time, which anchors the interval grid before the first fire.
    start: DateTime<Utc>,
    /// The last fire time saved in the store, if any.
    last_fired: Option<DateTime<Utc>>,
}

impl Entry {
    /// The time the next fire is calculated from: never before this version was
    /// published, so times that passed under an older schedule or while unpublished
    /// are not missed.
    fn base(&self) -> DateTime<Utc> {
        match self.last_fired {
            Some(last) => last.max(self.start),
            None => self.start,
        }
    }
}

/// Spawns the service's tasks. They must end when `shutdown` is cancelled.
pub(crate) fn start(state: &AppState, tasks: &mut JoinSet<()>, shutdown: &CancellationToken) {
    let state = state.clone();
    let shutdown = shutdown.clone();
    tasks.spawn(async move {
        run(&state, &shutdown).await;
    });
}

async fn run(state: &AppState, shutdown: &CancellationToken) {
    // Continue runs that were queued or running before the last stop, including a
    // queued run that a saved fire time left behind.
    if let Err(error) = state.engine().recover().await {
        tracing::warn!(%error, "could not recover interrupted runs at startup");
    }
    let mut publish_changes = crate::routes::workflows::subscribe_publish_changes();
    let mut entries = Vec::new();
    let mut reload_pending = true;
    let mut reload_retry_at: Option<DateTime<Utc>> = None;

    loop {
        let now = state.clock().now();
        if reload_pending && reload_retry_at.is_none_or(|at| now >= at) {
            match reload(state, &mut entries).await {
                Ok(()) => {
                    reload_pending = false;
                    reload_retry_at = None;
                }
                Err(error) => {
                    tracing::warn!(%error, "could not load schedules; retrying");
                    reload_retry_at = Some(now + TimeDelta::seconds(RETRY_DELAY_SECONDS));
                }
            }
        }

        run_due(state, &mut entries).await;
        let now = state.clock().now();
        let wake = combine_wakes(
            next_wake(&entries, now),
            reload_pending.then_some(reload_retry_at).flatten(),
        );

        tokio::select! {
            () = shutdown.cancelled() => return,
            () = sleep_until(state, wake) => {}
            received = publish_changes.recv() => match received {
                Ok(()) | Err(RecvError::Lagged(_)) => reload_pending = true,
                Err(RecvError::Closed) => return,
            },
        }
    }
}

fn combine_wakes(
    first: Option<DateTime<Utc>>,
    second: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    match (first, second) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

async fn sleep_until(state: &AppState, wake: Option<DateTime<Utc>>) {
    match wake {
        Some(deadline) => state.clock().sleep_until(deadline).await,
        None => pending::<()>().await,
    }
}

/// Loads every active schedule trigger from the store.
async fn reload(state: &AppState, entries: &mut Vec<Entry>) -> Result<(), StoreError> {
    let store = state.store();
    let active = store
        .find_active_triggers(&TriggerFilter {
            kind: Some(TriggerKind::Schedule),
            ..TriggerFilter::default()
        })
        .await?;

    let mut next_entries = Vec::with_capacity(active.len());
    let mut versions: HashMap<VersionId, Option<Arc<WorkflowVersion>>> = HashMap::new();
    for active in active {
        let version_id = active.version_id;
        let version = match versions.get(&version_id) {
            Some(version) => version.clone(),
            None => {
                let loaded = store.get_version(version_id).await?.map(Arc::new);
                versions.insert(version_id, loaded.clone());
                loaded
            }
        };
        let Some(version) = version else {
            tracing::warn!(
                workflow = %active.workflow_id,
                version = %version_id,
                "skipping a schedule trigger whose version is missing"
            );
            continue;
        };
        let node_id = active.trigger.node_id;
        let Some(node) = version.definition.node(&node_id) else {
            tracing::warn!(
                workflow = %active.workflow_id,
                node = %node_id,
                "skipping a schedule trigger whose step is missing"
            );
            continue;
        };
        if node.disabled || node.node_type != "trigger.schedule" {
            continue;
        }
        let schedule =
            match Schedule::from_params(&node.params, &version.definition.settings.timezone) {
                Ok(schedule) => schedule,
                Err(error) => {
                    tracing::warn!(
                        workflow = %active.workflow_id,
                        node = %node_id,
                        %error,
                        "skipping a schedule trigger with invalid parameters"
                    );
                    continue;
                }
            };
        let last_fired = store.last_fired(active.workflow_id, &node_id).await?;
        let entry = Entry {
            workflow_id: active.workflow_id,
            start: version.summary.created_at,
            version,
            node_id,
            schedule,
            last_fired,
        };
        if let Err(error) = entry.schedule.next_after(entry.base()) {
            tracing::warn!(
                workflow = %entry.workflow_id,
                node = %entry.node_id,
                %error,
                "skipping a schedule trigger with no next fire time"
            );
            continue;
        }
        next_entries.push(entry);
    }
    *entries = next_entries;
    Ok(())
}

/// The earliest fire time among the entries, or a short retry delay when an entry
/// is still due but could not be handled.
fn next_wake(entries: &[Entry], now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let mut wake: Option<DateTime<Utc>> = None;
    for entry in entries {
        let next = match entry.schedule.next_after(entry.base()) {
            Ok(next) => next,
            Err(error) => {
                tracing::warn!(
                    workflow = %entry.workflow_id,
                    node = %entry.node_id,
                    %error,
                    "could not calculate the next fire time"
                );
                continue;
            }
        };
        let next = if next <= now {
            now + TimeDelta::seconds(RETRY_DELAY_SECONDS)
        } else {
            next
        };
        wake = Some(wake.map_or(next, |current| current.min(next)));
    }
    wake
}

/// Fires or saves every due entry at the current time.
async fn run_due(state: &AppState, entries: &mut [Entry]) {
    for entry in entries.iter_mut() {
        if let Err(error) = handle_due(state, entry).await {
            tracing::warn!(
                workflow = %entry.workflow_id,
                node = %entry.node_id,
                %error,
                "could not fire a schedule trigger"
            );
        }
    }
}

async fn handle_due(state: &AppState, entry: &mut Entry) -> Result<(), StoreError> {
    let now = state.clock().now();
    let base = entry.base();
    let next = match entry.schedule.next_after(base) {
        Ok(next) => next,
        Err(error) => {
            tracing::warn!(
                workflow = %entry.workflow_id,
                node = %entry.node_id,
                %error,
                "could not calculate the next fire time"
            );
            return Ok(());
        }
    };
    if next > now {
        return Ok(());
    }
    let latest = match entry.schedule.latest_at_or_before(base, now) {
        Ok(Some(latest)) => latest,
        Ok(None) => return Ok(()),
        Err(error) => {
            tracing::warn!(
                workflow = %entry.workflow_id,
                node = %entry.node_id,
                %error,
                "could not find the latest due fire time"
            );
            return Ok(());
        }
    };

    let on_time = now - latest <= TimeDelta::seconds(ON_TIME_GRACE_SECONDS);
    let mut should_run = match entry.schedule.missed_run_policy() {
        MissedRunPolicy::RunLatest => true,
        MissedRunPolicy::Skip => on_time,
    };
    if should_run && entry.schedule.skip_if_running() && has_active_run(state, entry).await? {
        should_run = false;
    }

    let run = should_run.then(|| new_run(entry, latest, now));
    let run_id = run.as_ref().map(|run| run.id);
    let fired = state
        .store()
        .fire(entry.workflow_id, &entry.node_id, latest, run)
        .await?;
    if fired {
        entry.last_fired = Some(latest);
        if let Some(run_id) = run_id {
            start_queued_run(state, entry, run_id).await;
        }
    } else {
        // Another caller saved this time or a later one; follow the store.
        entry.last_fired = state
            .store()
            .last_fired(entry.workflow_id, &entry.node_id)
            .await?;
    }
    Ok(())
}

fn new_run(entry: &Entry, fired_at: DateTime<Utc>, now: DateTime<Utc>) -> NewRun {
    NewRun {
        id: RunId::new(),
        workflow_id: entry.workflow_id,
        version_id: Some(entry.version.summary.id),
        definition: entry.version.definition.clone(),
        trigger_node: entry.node_id.clone(),
        mode: RunMode::Published,
        input: schedule_input(fired_at),
        target_node: None,
        reuse: BTreeMap::new(),
        parent: None,
        dedupe_key: None,
        created_at: now,
    }
}

fn schedule_input(fired_at: DateTime<Utc>) -> Vec<Item> {
    let mut json = JsonMap::new();
    json.insert(
        "scheduled_at".to_owned(),
        Value::String(fired_at.to_rfc3339()),
    );
    vec![Item::new(json)]
}

async fn start_queued_run(state: &AppState, entry: &Entry, run_id: RunId) {
    let request = RunRequest {
        run_id,
        workflow_id: entry.workflow_id,
        version_id: Some(entry.version.summary.id),
        definition: entry.version.definition.clone(),
        trigger_node: entry.node_id.clone(),
        mode: RunMode::Published,
        input: schedule_input(entry.last_fired.unwrap_or(entry.start)),
        target_node: None,
        reuse: BTreeMap::new(),
        parent: None,
        dedupe_key: None,
    };
    if let Err(error) = state.engine().start(request).await {
        tracing::warn!(
            workflow = %entry.workflow_id,
            node = %entry.node_id,
            run = %run_id,
            %error,
            "could not start a queued scheduled run"
        );
    }
}

async fn has_active_run(state: &AppState, entry: &Entry) -> Result<bool, StoreError> {
    let page = state
        .store()
        .list_runs(&RunFilter {
            workflow_id: Some(entry.workflow_id),
            trigger_node: Some(entry.node_id.clone()),
            statuses: vec![RunStatus::Queued, RunStatus::Running, RunStatus::Waiting],
            limit: 1,
            ..RunFilter::default()
        })
        .await?;
    Ok(!page.runs.is_empty())
}
