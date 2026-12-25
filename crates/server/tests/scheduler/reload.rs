//! A storage error during a schedule reload must not stop the scheduler.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, TimeZone as _, Utc};
use ironpipe_core::{
    VersionId, Workflow, WorkflowId,
    store::{Publish, ScheduleStore, Store, TriggerKind, TriggerSpec, WorkflowStore},
    testkit::MemoryStore,
};
use serde_json::json;

use crate::flaky::FlakyStore;
use crate::support::{TestApp, schedule_workflow, scheduled_at};

fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .unwrap()
}

fn hourly_run_latest() -> serde_json::Value {
    json!({
        "mode": "cron",
        "cron": "0 * * * *",
        "missed_run_policy": "run_latest",
        "skip_if_running": false,
    })
}

async fn wait_failures_used(flaky: &FlakyStore) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while flaky.remaining_failures() > 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the scheduler attempts the reload");
}

#[tokio::test]
async fn a_failed_reload_keeps_schedules_running() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let inner = Arc::new(MemoryStore::new());
    let flaky = Arc::new(FlakyStore::new(Arc::clone(&inner)));
    let app = TestApp::new_with_custom_store(
        start,
        Arc::clone(&inner),
        Arc::clone(&flaky) as Arc<dyn Store>,
    )
    .await;
    let cookie = app.setup().await;

    let id = app
        .create_workflow(
            &cookie,
            schedule_workflow("Flaky reload", "UTC", hourly_run_latest()),
        )
        .await;
    flaky.fail_next_reloads(1);
    app.publish(&cookie, &id, "v1").await;
    wait_failures_used(&flaky).await;
    app.settle().await;

    // The retry after the delay loads the schedule and its due hour runs.
    app.advance_to(start + TimeDelta::hours(1));
    let workflow_id: WorkflowId = id.parse().unwrap();
    let runs = app.wait_for_runs(workflow_id, 1).await;
    let first = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&first), Some(start + TimeDelta::hours(1)));

    // Later hours keep firing.
    app.advance_to(start + TimeDelta::hours(2));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(start + TimeDelta::hours(2)));

    app.advance_to(start + TimeDelta::hours(3));
    let runs = app.wait_for_runs(workflow_id, 3).await;
    assert_eq!(runs.len(), 3);
    let third = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&third), Some(start + TimeDelta::hours(3)));
}

#[tokio::test]
async fn a_failed_startup_reload_retries_until_the_store_recovers() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let inner = Arc::new(MemoryStore::new());

    // Seed a published schedule before the scheduler starts.
    let workflow_id = WorkflowId::new();
    let draft = Workflow::from_value(schedule_workflow(
        "Startup retry",
        "UTC",
        hourly_run_latest(),
    ))
    .unwrap();
    inner
        .create_workflow(workflow_id, draft, start)
        .await
        .unwrap();
    inner
        .publish(Publish {
            workflow_id,
            expected_revision: 1,
            version_id: VersionId::new(),
            name: "v1".to_owned(),
            description: String::new(),
            triggers: vec![TriggerSpec {
                node_id: "schedule".to_owned(),
                kind: TriggerKind::Schedule,
                method: None,
                path: None,
            }],
            now: start,
        })
        .await
        .unwrap();

    let flaky = Arc::new(FlakyStore::new(Arc::clone(&inner)));
    flaky.fail_next_reloads(1);
    let app = TestApp::new_with_custom_store(
        start,
        Arc::clone(&inner),
        Arc::clone(&flaky) as Arc<dyn Store>,
    )
    .await;
    wait_failures_used(&flaky).await;
    app.settle().await;

    // Once the retry delay passes, the schedule loads and its missed hour runs.
    app.advance_to(start + TimeDelta::hours(1));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    let first = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&first), Some(start + TimeDelta::hours(1)));

    app.advance_to(start + TimeDelta::hours(2));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(start + TimeDelta::hours(2)));
    assert_eq!(
        inner.last_fired(workflow_id, "schedule").await.unwrap(),
        Some(start + TimeDelta::hours(2))
    );
}
