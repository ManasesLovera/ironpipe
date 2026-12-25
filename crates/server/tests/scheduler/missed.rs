//! Missed-run policies, clock jumps, and skip-while-active.

use chrono::{DateTime, TimeDelta, TimeZone as _, Utc};
use ironpipe_core::RunStatus;

use crate::support::{TestApp, active_run_for, cancel_run, schedule_workflow, scheduled_at};

fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .unwrap()
}

fn hourly(policy: &str, skip_if_running: bool) -> serde_json::Value {
    serde_json::json!({
        "mode": "interval",
        "interval": 3_600_000,
        "missed_run_policy": policy,
        "skip_if_running": skip_if_running,
    })
}

#[tokio::test]
async fn skip_policy_skips_missed_times_and_saves_the_latest() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow("Skip missed", "UTC", hourly("skip", false)),
        )
        .await;

    app.advance_to(start + TimeDelta::hours(1));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    let first = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&first), Some(start + TimeDelta::hours(1)));

    // Jump over 02:00 and 03:00; the latest missed time is 03:00.
    app.advance_to(start + TimeDelta::minutes(210));
    app.wait_for_last_fired(workflow_id, "schedule", start + TimeDelta::hours(3))
        .await;
    assert_eq!(app.runs(workflow_id).await.len(), 1);

    // The next grid time still fires.
    app.advance_to(start + TimeDelta::hours(4));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(start + TimeDelta::hours(4)));
}

#[tokio::test]
async fn run_latest_fires_once_for_the_latest_missed_time() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow("Run latest", "UTC", hourly("run_latest", false)),
        )
        .await;

    // Jump over 01:00, 02:00, and 03:00: exactly one run at 03:00.
    app.advance_to(start + TimeDelta::minutes(210));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    assert_eq!(runs.len(), 1);
    let first = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&first), Some(start + TimeDelta::hours(3)));

    // Next on-time fire continues from there.
    app.advance_to(start + TimeDelta::hours(4));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(start + TimeDelta::hours(4)));
}

#[tokio::test]
async fn cron_clock_jumps_follow_the_missed_run_policy() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;

    let skip_workflow = app
        .publish_schedule(
            &cookie,
            schedule_workflow(
                "Hourly skip",
                "UTC",
                serde_json::json!({
                    "mode": "cron",
                    "cron": "0 * * * *",
                    "missed_run_policy": "skip",
                    "skip_if_running": false,
                }),
            ),
        )
        .await;
    let latest_workflow = app
        .publish_schedule(
            &cookie,
            schedule_workflow(
                "Hourly latest",
                "UTC",
                serde_json::json!({
                    "mode": "cron",
                    "cron": "0 * * * *",
                    "missed_run_policy": "run_latest",
                    "skip_if_running": false,
                }),
            ),
        )
        .await;
    app.settle().await;

    app.advance_to(utc(2026, 1, 1, 1, 0, 0));
    app.wait_for_runs(skip_workflow, 1).await;
    app.wait_for_runs(latest_workflow, 1).await;

    // Jump to 03:30: both skip 02:00. The skip workflow saves 03:00 and runs
    // nothing; the run_latest workflow starts one run for 03:00.
    app.advance_to(utc(2026, 1, 1, 3, 30, 0));
    app.wait_for_last_fired(skip_workflow, "schedule", utc(2026, 1, 1, 3, 0, 0))
        .await;
    let latest_runs = app.wait_for_runs(latest_workflow, 2).await;
    let latest = app.wait_terminal(latest_runs[0].id).await;
    assert_eq!(scheduled_at(&latest), Some(utc(2026, 1, 1, 3, 0, 0)));
    assert_eq!(app.runs(skip_workflow).await.len(), 1);
    assert_eq!(app.runs(latest_workflow).await.len(), 2);

    app.advance_to(utc(2026, 1, 1, 4, 0, 0));
    let skip_runs = app.wait_for_runs(skip_workflow, 2).await;
    let skipped_then = app.wait_terminal(skip_runs[0].id).await;
    assert_eq!(scheduled_at(&skipped_then), Some(utc(2026, 1, 1, 4, 0, 0)));
    let latest_runs = app.wait_for_runs(latest_workflow, 3).await;
    let latest_then = app.wait_terminal(latest_runs[0].id).await;
    assert_eq!(scheduled_at(&latest_then), Some(utc(2026, 1, 1, 4, 0, 0)));
}

#[tokio::test]
async fn clock_jump_backward_does_not_repeat_a_fire() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow("Backwards", "UTC", hourly("skip", false)),
        )
        .await;

    app.advance_to(start + TimeDelta::hours(1));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    app.wait_terminal(runs[0].id).await;

    // Back before the fire and before the publish time: nothing fires again.
    app.fake.set(start + TimeDelta::minutes(30));
    app.settle().await;
    assert_eq!(app.runs(workflow_id).await.len(), 1);
    app.fake.set(start - TimeDelta::hours(1));
    app.settle().await;
    assert_eq!(app.runs(workflow_id).await.len(), 1);
    assert_eq!(
        app.last_fired(workflow_id, "schedule").await,
        Some(start + TimeDelta::hours(1))
    );

    // Moving forward again fires the next grid time once.
    app.advance_to(start + TimeDelta::hours(2));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(start + TimeDelta::hours(2)));
}

#[tokio::test]
async fn skip_if_running_skips_while_the_previous_run_is_active() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow("Skip running", "UTC", hourly("skip", true)),
        )
        .await;
    let active_id = active_run_for(&app, workflow_id).await;

    app.advance_to(start + TimeDelta::hours(1));
    app.wait_for_last_fired(workflow_id, "schedule", start + TimeDelta::hours(1))
        .await;
    assert_eq!(app.runs(workflow_id).await.len(), 1);

    cancel_run(&app, active_id).await;
    app.advance_to(start + TimeDelta::hours(2));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let started = app.wait_terminal(runs[0].id).await;
    assert_eq!(started.run.status, RunStatus::Success);
    assert_ne!(started.run.run.id, active_id);
    assert_eq!(scheduled_at(&started), Some(start + TimeDelta::hours(2)));
}

#[tokio::test]
async fn overlapping_runs_are_allowed_without_skip_if_running() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow("Overlap", "UTC", hourly("skip", false)),
        )
        .await;
    let active_id = active_run_for(&app, workflow_id).await;

    app.advance_to(start + TimeDelta::hours(1));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let started = app.wait_terminal(runs[0].id).await;
    assert_ne!(started.run.run.id, active_id);
    assert_eq!(scheduled_at(&started), Some(start + TimeDelta::hours(1)));
}
