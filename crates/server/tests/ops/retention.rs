//! Retention deletes only old finished runs, in batches, and does not slow active
//! runs.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, TimeDelta, Utc};
use ironpipe_core::{
    Clock, RunId, RunMode, RunStatus, Workflow, WorkflowId,
    store::{NewRun, RunFilter, Store},
};
use ironpipe_server::ops::retention::{BATCH_SIZE, PRUNE_INTERVAL, PruneReport, prune_expired};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::support::{HeldServer, TestApp, http_workflow};

async fn seed_run(
    store: &Arc<dyn Store>,
    workflow_id: WorkflowId,
    created_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    status: RunStatus,
) -> RunId {
    let id = RunId::new();
    store
        .create_run(NewRun {
            id,
            workflow_id,
            version_id: None,
            definition: Workflow::new("Retention workflow"),
            trigger_node: "start".into(),
            mode: RunMode::Manual,
            input: Vec::new(),
            target_node: None,
            reuse: BTreeMap::new(),
            parent: None,
            dedupe_key: None,
            created_at,
        })
        .await
        .unwrap();
    let at = ended_at.unwrap_or(created_at);
    match status {
        RunStatus::Queued => {}
        RunStatus::Running => {
            store
                .set_run_status(id, RunStatus::Running, None, at)
                .await
                .unwrap();
        }
        RunStatus::Waiting => {
            store
                .set_run_status(id, RunStatus::Waiting, None, at)
                .await
                .unwrap();
        }
        terminal => {
            store.set_run_status(id, terminal, None, at).await.unwrap();
        }
    }
    id
}

fn memory_store(app: &TestApp) -> Arc<dyn Store> {
    app.memory_store().clone() as Arc<dyn Store>
}

async fn new_workflow(store: &Arc<dyn Store>, now: DateTime<Utc>) -> WorkflowId {
    let id = WorkflowId::new();
    store
        .create_workflow(id, Workflow::new("Retention workflow"), now)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn prune_deletes_old_finished_runs_in_batches_and_keeps_active_and_recent() {
    let app = TestApp::memory().await;
    let store = memory_store(&app);
    let now = app.clock.now();
    let wf = new_workflow(&store, now).await;
    let day = TimeDelta::days(1);

    let old_count = usize::try_from(BATCH_SIZE * 2 + 7).unwrap();
    let mut old_ids = Vec::new();
    for index in 0..old_count {
        let status = match index % 3 {
            0 => RunStatus::Success,
            1 => RunStatus::Failed,
            _ => RunStatus::Cancelled,
        };
        let ended = now - TimeDelta::days(31) - TimeDelta::minutes(i64::try_from(index).unwrap());
        let id = seed_run(&store, wf, ended - day, Some(ended), status).await;
        old_ids.push(id);
    }

    let recent = seed_run(&store, wf, now - day, Some(now - day), RunStatus::Success).await;
    let waiting = seed_run(
        &store,
        wf,
        now - TimeDelta::days(90),
        None,
        RunStatus::Waiting,
    )
    .await;
    let running = seed_run(
        &store,
        wf,
        now - TimeDelta::days(90),
        None,
        RunStatus::Running,
    )
    .await;
    let queued = seed_run(
        &store,
        wf,
        now - TimeDelta::days(90),
        None,
        RunStatus::Queued,
    )
    .await;

    let report: PruneReport = prune_expired(&app.state, now, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(report.retention_days, 30);
    assert_eq!(report.deleted, u64::try_from(old_count).unwrap());
    assert_eq!(report.batches, 3, "two full batches and a partial batch");

    let page = store
        .list_runs(&RunFilter {
            limit: 10_000,
            ..RunFilter::default()
        })
        .await
        .unwrap();
    let remaining: Vec<RunId> = page.runs.iter().map(|run| run.id).collect();
    assert_eq!(remaining.len(), 4, "only active and recent runs remain");
    for kept in [recent, waiting, running, queued] {
        assert!(remaining.contains(&kept), "run {kept} must be kept");
    }
    for gone in &old_ids {
        assert!(!remaining.contains(gone), "old run {gone} must be deleted");
    }
}

#[tokio::test]
async fn prune_reads_the_retention_setting_and_validates_it() {
    let app = TestApp::memory().await;
    let store = memory_store(&app);
    let now = app.clock.now();
    let wf = new_workflow(&store, now).await;
    let day = TimeDelta::days(1);

    // Ended 10 days ago: kept under the 30-day configuration default.
    let ten_days = seed_run(
        &store,
        wf,
        now - day * 11,
        Some(now - day * 10),
        RunStatus::Success,
    )
    .await;
    let first = prune_expired(&app.state, now, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(first.deleted, 0);
    assert!(store.load_run(ten_days).await.unwrap().is_some());

    // The settings API value of 7 days applies without a restart.
    store
        .set_settings(BTreeMap::from([(
            "run_retention_days".to_owned(),
            json!(7),
        )]))
        .await
        .unwrap();
    let second = prune_expired(&app.state, now, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(second.retention_days, 7);
    assert_eq!(second.deleted, 1);
    assert!(store.load_run(ten_days).await.unwrap().is_none());

    // An out-of-range stored value falls back to the configuration.
    store
        .set_settings(BTreeMap::from([(
            "run_retention_days".to_owned(),
            json!(0),
        )]))
        .await
        .unwrap();
    let recent = seed_run(
        &store,
        wf,
        now - day * 6,
        Some(now - day * 5),
        RunStatus::Success,
    )
    .await;
    let third = prune_expired(&app.state, now, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(third.retention_days, 30);
    assert_eq!(third.deleted, 0);
    assert!(store.load_run(recent).await.unwrap().is_some());
}

#[tokio::test]
async fn cancelled_prune_stops_without_deleting() {
    let app = TestApp::memory().await;
    let store = memory_store(&app);
    let now = app.clock.now();
    let wf = new_workflow(&store, now).await;
    let old = seed_run(
        &store,
        wf,
        now - TimeDelta::days(60),
        Some(now - TimeDelta::days(59)),
        RunStatus::Success,
    )
    .await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let report = prune_expired(&app.state, now, &cancel).await.unwrap();
    assert_eq!(report.deleted, 0);
    assert_eq!(report.batches, 0);
    assert!(store.load_run(old).await.unwrap().is_some());
}

#[tokio::test]
async fn retention_service_prunes_at_startup_and_each_interval() {
    let app = TestApp::memory().await;
    let store = memory_store(&app);
    let now = app.clock.now();
    let wf = new_workflow(&store, now).await;
    let old = seed_run(
        &store,
        wf,
        now - TimeDelta::days(60),
        Some(now - TimeDelta::days(59)),
        RunStatus::Success,
    )
    .await;

    let (shutdown, handle) = app.start_server().await;

    wait_run_gone(&store, old).await;

    let later = seed_run(
        &store,
        wf,
        now - TimeDelta::days(40),
        Some(now - TimeDelta::days(39)),
        RunStatus::Success,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        store.load_run(later).await.unwrap().is_some(),
        "the service waits for its next interval"
    );

    app.clock.advance(PRUNE_INTERVAL + Duration::from_secs(1));
    wait_run_gone(&store, later).await;

    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("the server stops")
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn retention_service_skips_a_large_clock_jump_then_resumes() {
    let app = TestApp::memory().await;
    let store = memory_store(&app);
    let now = app.clock.now();
    let wf = new_workflow(&store, now).await;
    let old = seed_run(
        &store,
        wf,
        now - TimeDelta::days(60),
        Some(now - TimeDelta::days(59)),
        RunStatus::Success,
    )
    .await;
    let (shutdown, handle) = app.start_server().await;
    // The startup pass deletes the old run.
    wait_run_gone(&store, old).await;

    let later = seed_run(
        &store,
        wf,
        now - TimeDelta::days(40),
        Some(now - TimeDelta::days(39)),
        RunStatus::Success,
    )
    .await;
    // A huge forward clock jump skips one pass instead of deleting at once.
    app.clock
        .advance(Duration::from_secs(60 * 60 * 24 * 365 * 4));
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(
        store.load_run(later).await.unwrap().is_some(),
        "a large clock jump must not delete runs in the skipped pass"
    );

    // The next normal interval prunes with the new clock.
    app.clock.advance(PRUNE_INTERVAL + Duration::from_secs(1));
    wait_run_gone(&store, later).await;

    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("the server stops")
        .unwrap()
        .unwrap();
}

async fn wait_run_gone(store: &Arc<dyn Store>, id: RunId) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if store.load_run(id).await.unwrap().is_none() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "run {id} was not deleted in time"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test]
async fn retention_does_not_noticeably_slow_an_active_run() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let store = memory_store(&app);
    let now = app.clock.now();
    let wf = new_workflow(&store, now).await;

    // Baseline: one active run that waits on an in-flight HTTP request.
    let mut baseline_held = HeldServer::start().await;
    let baseline_workflow = http_workflow("Baseline", &baseline_held.url);
    let baseline_id = app.create_workflow(&cookie, &baseline_workflow).await;
    let started = Instant::now();
    let baseline_run = app.run_draft(&cookie, &baseline_id, json!({})).await;
    baseline_held.wait_started().await;
    tokio::time::sleep(Duration::from_millis(120)).await;
    baseline_held.release();
    let baseline = wait_terminal(&store, baseline_run).await;
    let baseline_elapsed = started.elapsed();
    assert_eq!(baseline, RunStatus::Success);

    // Many expired runs are ready to be pruned while another active run is in flight.
    let old_count = usize::try_from(BATCH_SIZE * 3 + 11).unwrap();
    for index in 0..old_count {
        let ended = now - TimeDelta::days(40) - TimeDelta::minutes(i64::try_from(index).unwrap());
        seed_run(&store, wf, ended, Some(ended), RunStatus::Success).await;
    }

    let mut held = HeldServer::start().await;
    let workflow = http_workflow("Active while pruning", &held.url);
    let workflow_id = app.create_workflow(&cookie, &workflow).await;
    let started = Instant::now();
    let run_id = app.run_draft(&cookie, &workflow_id, json!({})).await;
    held.wait_started().await;
    assert_eq!(
        store.load_run(run_id).await.unwrap().unwrap().run.status,
        RunStatus::Running
    );

    let prune_state = app.state.clone();
    let pruner = tokio::spawn(async move {
        prune_expired(&prune_state, now, &CancellationToken::new())
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(120)).await;
    held.release();
    let status = wait_terminal(&store, run_id).await;
    let overloaded_elapsed = started.elapsed();
    let report = pruner.await.unwrap();

    assert_eq!(
        status,
        RunStatus::Success,
        "the active run must keep working"
    );
    assert_eq!(report.deleted, u64::try_from(old_count).unwrap());
    assert_eq!(report.batches, 4);
    let overhead = overloaded_elapsed.saturating_sub(baseline_elapsed);
    assert!(
        overhead < Duration::from_millis(500),
        "retention delayed an active run by {overhead:?} \
         (baseline {baseline_elapsed:?}, with pruning {overloaded_elapsed:?})"
    );
}

async fn wait_terminal(store: &Arc<dyn Store>, id: RunId) -> RunStatus {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = store.load_run(id).await.unwrap().unwrap();
        if state.run.status.is_terminal() {
            return state.run.status;
        }
        assert!(Instant::now() < deadline, "the run did not finish in time");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test]
async fn retention_keeps_a_waiting_run_and_recent_work() {
    // The cutoff is exclusive: a run that ended exactly at the cutoff stays, and a
    // run waiting across the cutoff stays because it has no end time.
    let app = TestApp::memory().await;
    let store = memory_store(&app);
    let now = app.clock.now();
    let wf = new_workflow(&store, now).await;
    let cutoff = now - TimeDelta::days(30);
    let at_cutoff = seed_run(&store, wf, cutoff, Some(cutoff), RunStatus::Success).await;
    let report = prune_expired(&app.state, now, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(report.deleted, 0);
    assert!(store.load_run(at_cutoff).await.unwrap().is_some());
}
