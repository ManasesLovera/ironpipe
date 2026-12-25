//! Fake-clock tests for daylight saving changes and leap days.

use chrono::{DateTime, TimeZone as _, Utc};

use crate::support::{TestApp, schedule_workflow, scheduled_at};

fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .unwrap()
}

#[tokio::test]
async fn spring_forward_skipped_time_runs_once_at_the_next_valid_time() {
    // New York jumps from 02:00 EST to 03:00 EDT on 2026-03-08.
    let start = utc(2026, 3, 8, 5, 0, 0); // 00:00 EST
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow(
                "Early morning",
                "America/New_York",
                serde_json::json!({
                    "mode": "cron",
                    "cron": "30 2 * * *",
                    "missed_run_policy": "skip",
                    "skip_if_running": false,
                }),
            ),
        )
        .await;

    // 02:30 does not exist; it runs once at 03:00 EDT (07:00 UTC).
    app.advance_to(utc(2026, 3, 8, 7, 0, 0));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    let first = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&first), Some(utc(2026, 3, 8, 7, 0, 0)));

    // No second fire later in the same transition hour.
    app.advance_to(utc(2026, 3, 8, 7, 30, 0));
    app.settle().await;
    assert_eq!(app.runs(workflow_id).await.len(), 1);

    // The next day is at the normal EDT offset: 02:30 EDT is 06:30 UTC.
    app.advance_to(utc(2026, 3, 9, 6, 30, 0));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(utc(2026, 3, 9, 6, 30, 0)));
}

#[tokio::test]
async fn fall_back_repeated_time_runs_once() {
    // New York repeats 01:00 to 02:00 on 2026-11-01.
    let start = utc(2026, 11, 1, 4, 0, 0); // 00:00 EDT
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow(
                "Repeated hour",
                "America/New_York",
                serde_json::json!({
                    "mode": "cron",
                    "cron": "30 1 * * *",
                    "missed_run_policy": "skip",
                    "skip_if_running": false,
                }),
            ),
        )
        .await;

    // First occurrence: 01:30 EDT is 05:30 UTC.
    app.advance_to(utc(2026, 11, 1, 5, 30, 0));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    let first = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&first), Some(utc(2026, 11, 1, 5, 30, 0)));

    // Second occurrence: 01:30 EST is 06:30 UTC, the same wall clock time.
    app.advance_to(utc(2026, 11, 1, 6, 30, 0));
    app.settle().await;
    assert_eq!(app.runs(workflow_id).await.len(), 1);

    // The next fire is the next day's 01:30 EST.
    app.advance_to(utc(2026, 11, 2, 6, 30, 0));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(utc(2026, 11, 2, 6, 30, 0)));
}

#[tokio::test]
async fn interval_across_spring_forward_stays_on_elapsed_time() {
    let start = utc(2026, 3, 8, 5, 0, 0); // 00:00 EST
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow(
                "Hourly across DST",
                "America/New_York",
                serde_json::json!({
                    "mode": "interval",
                    "interval": 3_600_000,
                    "missed_run_policy": "skip",
                    "skip_if_running": false,
                }),
            ),
        )
        .await;

    for (step, hour) in [6, 7, 8].into_iter().enumerate() {
        let target = utc(2026, 3, 8, hour, 0, 0);
        app.advance_to(target);
        let runs = app.wait_for_runs(workflow_id, step + 1).await;
        let state = app.wait_terminal(runs[0].id).await;
        assert_eq!(scheduled_at(&state), Some(target));
    }
    assert_eq!(app.runs(workflow_id).await.len(), 3);
}

#[tokio::test]
async fn leap_day_fires_on_the_day() {
    let start = utc(2028, 2, 28, 23, 59, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow(
                "Leap day",
                "UTC",
                serde_json::json!({
                    "mode": "cron",
                    "cron": "0 0 29 2 *",
                    "missed_run_policy": "skip",
                    "skip_if_running": false,
                }),
            ),
        )
        .await;

    app.advance_to(utc(2028, 2, 29, 0, 0, 0));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    let first = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&first), Some(utc(2028, 2, 29, 0, 0, 0)));

    // The next leap day is four years later.
    app.advance_to(utc(2032, 2, 29, 0, 0, 0));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(utc(2032, 2, 29, 0, 0, 0)));
}
