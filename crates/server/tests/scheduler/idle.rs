//! Idle cost with 1,000 schedules: the scheduler sleeps until the next event and
//! uses almost no processor time.
//!
//! Recorded measurement on Linux (100 Hz process clock): 0 clock ticks of user and
//! system processor time over 1.2 s while idle with 1,000 active schedules, and no
//! extra sleeps on the injected clock.

use std::time::Duration;

use chrono::{DateTime, TimeDelta, TimeZone as _, Utc};
use serde_json::{Value, json};

use crate::support::{TestApp, schedule_workflow};

fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .unwrap()
}

fn many_schedules(count: usize) -> Value {
    let nodes: Vec<Value> = (0..count)
        .map(|index| {
            json!({
                "id": format!("s{index}"),
                "type": "trigger.schedule",
                "type_version": 1,
                "name": format!("Schedule {index}"),
                "position": { "x": 0.0, "y": 0.0 },
                "params": {
                    "mode": "interval",
                    "interval": 3_600_000,
                    "missed_run_policy": "skip",
                    "skip_if_running": false,
                },
            })
        })
        .collect();
    json!({
        "format": 1,
        "name": "A thousand schedules",
        "settings": {
            "timezone": "UTC",
            "timeout_ms": 300_000,
            "error_workflow": null,
            "save_runs": "all",
        },
        "nodes": nodes,
        "edges": [],
    })
}

/// User and system processor time of this process in clock ticks.
fn cpu_ticks() -> Option<u64> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let after = &stat[stat.rfind(')')? + 2..];
    let fields: Vec<&str> = after.split_whitespace().collect();
    // Field 1 is the state, so utime (field 14) is at index 11 and stime at 12.
    let utime = fields.get(11)?.parse::<u64>().ok()?;
    let stime = fields.get(12)?.parse::<u64>().ok()?;
    Some(utime + stime)
}

#[tokio::test]
async fn a_thousand_idle_schedules_sleep_until_the_next_event() {
    let start = utc(2026, 1, 1, 0, 0, 0);
    let app = TestApp::new_at_exclusive(start).await;
    let cookie = app.setup().await;

    let many_json = many_schedules(1_000);
    let many_id = app
        .create_workflow(&cookie, many_json)
        .await
        .parse::<ironpipe_core::WorkflowId>()
        .unwrap();
    app.publish(&cookie, &many_id.to_string(), "v1").await;
    let probe_id = app
        .publish_schedule(
            &cookie,
            schedule_workflow(
                "Probe",
                "UTC",
                json!({
                    "mode": "interval",
                    "interval": 60_000,
                    "missed_run_policy": "skip",
                    "skip_if_running": false,
                }),
            ),
        )
        .await;
    app.settle().await;

    // The probe proves the scheduler has loaded the schedules; the 1,000 long
    // intervals are not due yet.
    app.advance_to(start + TimeDelta::minutes(1));
    let probe_runs = app.wait_for_runs(probe_id, 1).await;
    app.wait_terminal(probe_runs[0].id).await;
    app.settle().await;
    assert!(app.runs(many_id).await.is_empty());

    let sleeps_before = app.clock.sleeps();
    let cpu_before = cpu_ticks();
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    let cpu_after = cpu_ticks();
    let sleeps_after = app.clock.sleeps();

    assert_eq!(
        sleeps_after, sleeps_before,
        "the scheduler must sleep until an event instead of polling"
    );
    if let (Some(before), Some(after)) = (cpu_before, cpu_after) {
        let delta = after.saturating_sub(before);
        println!("idle CPU with 1000 schedules over 1.2 s: {delta} ticks");
        assert!(
            delta <= 2,
            "1,000 idle schedules used too much processor time: {delta} ticks over 1.2 s"
        );
    }

    assert_eq!(app.runs(probe_id).await.len(), 1);
    assert!(app.runs(many_id).await.is_empty());
}
