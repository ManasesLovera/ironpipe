//! Restarting the server neither repeats a saved fire nor loses the schedule.

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, TimeZone as _, Utc};
use ironpipe_core::{
    Item, JsonMap, RunId, RunMode, RunStatus,
    store::{NewRun, ScheduleStore, WorkflowStore},
};
use serde_json::Value;

use crate::support::{TestApp, schedule_workflow, scheduled_at};

fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .unwrap()
}

fn hourly(policy: &str) -> serde_json::Value {
    serde_json::json!({
        "mode": "interval",
        "interval": 3_600_000,
        "missed_run_policy": policy,
        "skip_if_running": false,
    })
}

#[tokio::test]
async fn restart_does_not_repeat_a_fired_time() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let mut app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(&cookie, schedule_workflow("Restart", "UTC", hourly("skip")))
        .await;

    app.advance_to(start + TimeDelta::hours(1));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    app.wait_terminal(runs[0].id).await;
    app.settle().await;

    app.restart().await;
    app.settle().await;
    assert_eq!(app.runs(workflow_id).await.len(), 1);
    assert_eq!(
        app.last_fired(workflow_id, "schedule").await,
        Some(start + TimeDelta::hours(1))
    );

    app.advance_to(start + TimeDelta::hours(2));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(start + TimeDelta::hours(2)));
}

#[tokio::test]
async fn restart_applies_the_missed_run_policy() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let mut app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow("Restart missed", "UTC", hourly("skip")),
        )
        .await;

    app.advance_to(start + TimeDelta::hours(1));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    app.wait_terminal(runs[0].id).await;
    app.settle().await;

    // The 02:00 fire time passes while the server is stopped.
    app.stop().await;
    app.advance_to(start + TimeDelta::minutes(150));
    app.restart().await;

    app.wait_for_last_fired(workflow_id, "schedule", start + TimeDelta::hours(2))
        .await;
    assert_eq!(app.runs(workflow_id).await.len(), 1);

    app.advance_to(start + TimeDelta::hours(3));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(start + TimeDelta::hours(3)));
}

#[tokio::test]
async fn restart_starts_a_queued_run_saved_with_its_fire_time() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let mut app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(&cookie, schedule_workflow("Crash", "UTC", hourly("skip")))
        .await;
    app.settle().await;
    app.stop().await;

    // Simulate a crash after the fire time and its queued run were saved, before
    // the engine started the run.
    let record = app.store.get_workflow(workflow_id).await.unwrap().unwrap();
    let version_id = record.published_version_id.unwrap();
    let version = app.store.get_version(version_id).await.unwrap().unwrap();
    let fired_at = start + TimeDelta::hours(1);
    let run_id = RunId::new();
    let mut json = JsonMap::new();
    json.insert(
        "scheduled_at".to_owned(),
        Value::String(fired_at.to_rfc3339()),
    );
    let saved = app
        .store
        .fire(
            workflow_id,
            "schedule",
            fired_at,
            Some(NewRun {
                id: run_id,
                workflow_id,
                version_id: Some(version_id),
                definition: version.definition,
                trigger_node: "schedule".to_owned(),
                mode: RunMode::Published,
                input: vec![Item::new(json)],
                target_node: None,
                reuse: BTreeMap::new(),
                parent: None,
                dedupe_key: None,
                created_at: fired_at,
            }),
        )
        .await
        .unwrap();
    assert!(saved);
    assert_eq!(app.runs(workflow_id).await.len(), 1);

    app.advance_to(fired_at);
    app.restart().await;

    // Recovery starts the queued run; the saved fire time is not repeated.
    let state = app.wait_terminal(run_id).await;
    assert_eq!(state.run.status, RunStatus::Success);
    assert_eq!(scheduled_at(&state), Some(fired_at));
    assert_eq!(app.runs(workflow_id).await.len(), 1);

    app.advance_to(start + TimeDelta::hours(2));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_ne!(second.run.run.id, run_id);
    assert_eq!(scheduled_at(&second), Some(start + TimeDelta::hours(2)));
}
