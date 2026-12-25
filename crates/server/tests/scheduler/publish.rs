//! The scheduler reacts to publishing, unpublishing, and republishing without a
//! restart.

use chrono::{DateTime, TimeDelta, TimeZone as _, Utc};

use crate::support::{TestApp, schedule_workflow, scheduled_at};

fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .unwrap()
}

fn interval_schedule(ms: i64) -> serde_json::Value {
    serde_json::json!({
        "mode": "interval",
        "interval": ms,
        "missed_run_policy": "skip",
        "skip_if_running": false,
    })
}

#[tokio::test]
async fn republish_changes_the_schedule_immediately() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;

    let id = app
        .create_workflow(
            &cookie,
            schedule_workflow("Slow", "UTC", interval_schedule(3_600_000)),
        )
        .await;
    app.publish(&cookie, &id, "v1").await;
    app.settle().await;

    // Publish v2 with a five-minute interval.
    let revision = app
        .save_draft(
            &cookie,
            &id,
            1,
            schedule_workflow("Fast", "UTC", interval_schedule(300_000)),
        )
        .await;
    assert_eq!(revision, 2);
    let version_id = app.publish(&cookie, &id, "v2").await;
    app.settle().await;

    app.advance_to(start + TimeDelta::minutes(5));
    let workflow_id = id.parse().unwrap();
    let runs = app.wait_for_runs(workflow_id, 1).await;
    let first = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&first), Some(start + TimeDelta::minutes(5)));
    assert_eq!(first.run.run.version_id, Some(version_id.parse().unwrap()));

    app.advance_to(start + TimeDelta::minutes(10));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(start + TimeDelta::minutes(10)));
}

#[tokio::test]
async fn unpublish_stops_and_publish_resumes_without_a_restart() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;

    let draft = schedule_workflow("Toggle", "UTC", interval_schedule(3_600_000));
    let id = app.create_workflow(&cookie, draft.clone()).await;
    app.publish(&cookie, &id, "v1").await;
    app.settle().await;

    app.unpublish(&cookie, &id).await;
    app.settle().await;

    // The fire time passes while unpublished: nothing runs.
    app.advance_to(start + TimeDelta::hours(1));
    app.settle().await;
    let workflow_id = id.parse().unwrap();
    assert!(app.runs(workflow_id).await.is_empty());
    assert_eq!(app.last_fired(workflow_id, "schedule").await, None);

    // Publishing again starts a fresh schedule from the publish time.
    app.publish(&cookie, &id, "v2").await;
    app.settle().await;
    assert!(app.runs(workflow_id).await.is_empty());

    app.advance_to(start + TimeDelta::hours(2));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    let first = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&first), Some(start + TimeDelta::hours(2)));
}

#[tokio::test]
async fn republish_with_run_latest_does_not_run_times_before_the_publish() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;

    let daily = |hour: u32| {
        serde_json::json!({
            "mode": "cron",
            "cron": format!("0 {hour} * * *"),
            "missed_run_policy": "run_latest",
            "skip_if_running": false,
        })
    };

    let id = app
        .create_workflow(&cookie, schedule_workflow("Moving", "UTC", daily(9)))
        .await;
    app.publish(&cookie, &id, "v1").await;
    app.settle().await;

    // The 09:00 run fires.
    app.advance_to(utc(2026, 1, 1, 9, 0, 0));
    let workflow_id: ironpipe_core::WorkflowId = id.parse().unwrap();
    let runs = app.wait_for_runs(workflow_id, 1).await;
    app.wait_terminal(runs[0].id).await;

    // Change the time to 12:00 and publish at 15:00: 12:00 passed under the old
    // schedule and must not run now.
    let revision = app
        .save_draft(
            &cookie,
            &id,
            1,
            schedule_workflow("Moved", "UTC", daily(12)),
        )
        .await;
    assert_eq!(revision, 2);
    app.advance_to(utc(2026, 1, 1, 15, 0, 0));
    let version_id = app.publish(&cookie, &id, "v2").await;
    app.settle().await;
    assert_eq!(app.runs(workflow_id).await.len(), 1);

    // The next 12:00 after the publish is the next day.
    app.advance_to(utc(2026, 1, 2, 12, 0, 0));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(utc(2026, 1, 2, 12, 0, 0)));
    assert_eq!(second.run.run.version_id, Some(version_id.parse().unwrap()));
    assert_eq!(app.runs(workflow_id).await.len(), 2);
}

#[tokio::test]
async fn republish_after_days_unpublished_with_run_latest_does_not_run_immediately() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let draft = schedule_workflow(
        "Paused",
        "UTC",
        serde_json::json!({
            "mode": "cron",
            "cron": "0 9 * * *",
            "missed_run_policy": "run_latest",
            "skip_if_running": false,
        }),
    );
    let id = app.create_workflow(&cookie, draft).await;
    app.publish(&cookie, &id, "v1").await;
    app.settle().await;

    app.advance_to(utc(2026, 1, 1, 9, 0, 0));
    let workflow_id: ironpipe_core::WorkflowId = id.parse().unwrap();
    let runs = app.wait_for_runs(workflow_id, 1).await;
    app.wait_terminal(runs[0].id).await;

    app.unpublish(&cookie, &id).await;
    app.settle().await;

    // Days pass before publishing again.
    app.advance_to(utc(2026, 1, 5, 9, 30, 0));
    app.publish(&cookie, &id, "v2").await;
    app.settle().await;
    assert_eq!(app.runs(workflow_id).await.len(), 1);

    app.advance_to(utc(2026, 1, 6, 9, 0, 0));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(utc(2026, 1, 6, 9, 0, 0)));
    assert_eq!(app.runs(workflow_id).await.len(), 2);
}
