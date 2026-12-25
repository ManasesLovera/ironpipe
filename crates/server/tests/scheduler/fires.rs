//! Tests for scheduled fires: intervals, cron in the workflow timezone, and the
//! item passed to the run.

use chrono::{DateTime, TimeZone as _, Utc};
use ironpipe_core::{RunMode, RunStatus, VersionId, store::WorkflowStore};

use crate::support::{TestApp, schedule_workflow, scheduled_at};

fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .unwrap()
}

#[tokio::test]
async fn interval_fires_without_drift_and_passes_the_scheduled_time() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow(
                "Every ten seconds",
                "UTC",
                serde_json::json!({
                    "mode": "interval",
                    "interval": 10_000,
                    "missed_run_policy": "skip",
                    "skip_if_running": false,
                }),
            ),
        )
        .await;

    app.advance_to(start + chrono::TimeDelta::seconds(10));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    assert_eq!(runs.len(), 1);
    let first = app.wait_terminal(runs[0].id).await;
    assert_eq!(first.run.status, RunStatus::Success);
    assert_eq!(first.run.run.mode, RunMode::Published);
    assert_eq!(first.run.run.trigger_node, "schedule");
    assert_eq!(
        first.run.run.version_id,
        Some(app_published_version(&app, workflow_id).await)
    );
    assert_eq!(
        scheduled_at(&first),
        Some(start + chrono::TimeDelta::seconds(10))
    );

    // Wake late: the fire time is still the grid time, not the wake time.
    app.advance_to(start + chrono::TimeDelta::seconds(27));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second_id = runs[0].id;
    assert_ne!(second_id, first.run.run.id);
    let second = app.wait_terminal(second_id).await;
    assert_eq!(second.run.status, RunStatus::Success);
    assert_eq!(
        scheduled_at(&second),
        Some(start + chrono::TimeDelta::seconds(20))
    );

    // The next fire stays on the original grid.
    app.advance_to(start + chrono::TimeDelta::seconds(30));
    let runs = app.wait_for_runs(workflow_id, 3).await;
    assert_eq!(runs.len(), 3);
    let third_id = runs[0].id;
    let third = app.wait_terminal(third_id).await;
    assert_eq!(
        scheduled_at(&third),
        Some(start + chrono::TimeDelta::seconds(30))
    );
    assert_eq!(
        app.last_fired(workflow_id, "schedule").await,
        Some(start + chrono::TimeDelta::seconds(30))
    );
}

#[tokio::test]
async fn cron_fires_in_the_workflow_timezone_on_weekdays_only() {
    // Friday 2026-01-02 13:59 UTC is 08:59 in New York.
    let start = utc(2026, 1, 2, 13, 59, 0);
    let app = TestApp::new_at(start).await;
    let cookie = app.setup().await;
    let workflow_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow(
                "Weekday mornings",
                "America/New_York",
                serde_json::json!({
                    "mode": "cron",
                    "cron": "0 9 * * 1-5",
                    "missed_run_policy": "skip",
                    "skip_if_running": false,
                }),
            ),
        )
        .await;

    app.advance_to(utc(2026, 1, 2, 14, 0, 0));
    let runs = app.wait_for_runs(workflow_id, 1).await;
    let first = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&first), Some(utc(2026, 1, 2, 14, 0, 0)));

    // Saturday and Sunday are skipped; Monday 09:00 EST is 14:00 UTC.
    app.advance_to(utc(2026, 1, 5, 14, 0, 0));
    let runs = app.wait_for_runs(workflow_id, 2).await;
    assert_eq!(runs.len(), 2);
    let second = app.wait_terminal(runs[0].id).await;
    assert_eq!(scheduled_at(&second), Some(utc(2026, 1, 5, 14, 0, 0)));
}

async fn app_published_version(app: &TestApp, workflow_id: ironpipe_core::WorkflowId) -> VersionId {
    app.store
        .get_workflow(workflow_id)
        .await
        .unwrap()
        .unwrap()
        .published_version_id
        .unwrap()
}
