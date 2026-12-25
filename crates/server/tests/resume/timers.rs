//! Timer waking, restart survival, and the 10,000 timers measurement.
//!
//! Recorded measurement on Linux in a debug test build: see the test output for the
//! due latency with no extra timers and with 10,000 future timers. The test asserts
//! the difference stays small and prints both times; the service reads only the
//! indexed earliest wake time and the due rows, so the count of future timers does
//! not enter the wake path.

use std::time::Duration;

use chrono::TimeDelta;
use ironpipe_core::RunStatus;
use serde_json::json;
use tokio::time::Instant;

use crate::support::{TestApp, approval_workflow, form_fields, resume_path, wait_workflow};

fn step_json(state: &ironpipe_core::store::RunState, node_id: &str) -> serde_json::Value {
    let step = state
        .steps
        .iter()
        .find(|step| step.node_id == node_id)
        .unwrap_or_else(|| panic!("no step {node_id}"));
    serde_json::Value::Object(step.output.as_ref().unwrap()["main"][0].json.clone())
}

#[tokio::test]
async fn duration_and_until_waits_wake_through_the_timer_service() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let until = app.now() + TimeDelta::seconds(8);
    let duration_id = app
        .create_workflow(
            &cookie,
            &wait_workflow(json!({ "mode": "duration", "duration_ms": 5000 })),
        )
        .await;
    let until_id = app
        .create_workflow(
            &cookie,
            &wait_workflow(json!({ "mode": "until", "until": until.to_rfc3339() })),
        )
        .await;
    let duration_run = app
        .run_draft(&cookie, &duration_id, json!({ "order": 1 }))
        .await;
    let until_run = app
        .run_draft(&cookie, &until_id, json!({ "order": 2 }))
        .await;
    app.wait_waiting(duration_run).await;
    app.wait_waiting(until_run).await;

    app.advance(Duration::from_millis(5000));
    let duration_done = app.wait_terminal(duration_run).await;
    assert_eq!(duration_done.run.status, RunStatus::Success);
    assert_eq!(
        step_json(&duration_done, "main_step")["branch"],
        json!("main")
    );
    assert_eq!(app.load_run(until_run).await.run.status, RunStatus::Waiting);

    app.advance(Duration::from_millis(3000));
    let until_done = app.wait_terminal(until_run).await;
    assert_eq!(until_done.run.status, RunStatus::Success);
    let output = step_json(&until_done, "main_step");
    assert_eq!(output["branch"], json!("main"));
    assert_eq!(output["order"], json!(2));
}

#[tokio::test]
async fn timeouts_resume_wait_and_approval_on_their_timeout_outputs() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let wait_id = app
        .create_workflow(
            &cookie,
            &wait_workflow(json!({
                "mode": "form",
                "timeout_ms": 2000,
                "fields": form_fields()
            })),
        )
        .await;
    let wait_run = app
        .run_draft(&cookie, &wait_id, json!({ "order": 1 }))
        .await;
    app.wait_waiting(wait_run).await;

    let approval_id = app
        .create_workflow(
            &cookie,
            &approval_workflow("Approve?", "", json!({ "timeout_ms": 5000 })),
        )
        .await;
    let approval_run = app
        .run_draft(&cookie, &approval_id, json!({ "order": 2 }))
        .await;
    app.wait_waiting(approval_run).await;

    app.advance(Duration::from_millis(2000));
    let wait_done = app.wait_terminal(wait_run).await;
    assert_eq!(wait_done.run.status, RunStatus::Success);
    let output = step_json(&wait_done, "timeout_step");
    assert_eq!(output["branch"], json!("timeout"));
    let main_step = wait_done
        .steps
        .iter()
        .find(|step| step.node_id == "main_step")
        .unwrap();
    assert_eq!(main_step.status, ironpipe_core::StepStatus::Skipped);
    assert_eq!(
        app.load_run(approval_run).await.run.status,
        RunStatus::Waiting
    );

    app.advance(Duration::from_millis(3000));
    let approval_done = app.wait_terminal(approval_run).await;
    assert_eq!(approval_done.run.status, RunStatus::Success);
    let output = step_json(&approval_done, "timeout_step");
    assert_eq!(output["branch"], json!("timeout"));
    assert_eq!(
        output["approval"],
        json!({ "decision": "timeout", "comment": null })
    );
}

#[tokio::test]
async fn every_wait_type_survives_a_restart_and_due_timers_wake_after_it() {
    let mut app = TestApp::sqlite().await;
    let cookie = app.setup().await;

    let duration_id = app
        .create_workflow(
            &cookie,
            &wait_workflow(json!({ "mode": "duration", "duration_ms": 5000 })),
        )
        .await;
    let until = app.now() + TimeDelta::seconds(9);
    let until_id = app
        .create_workflow(
            &cookie,
            &wait_workflow(json!({ "mode": "until", "until": until.to_rfc3339() })),
        )
        .await;
    let webhook_id = app
        .create_workflow(
            &cookie,
            &wait_workflow(json!({ "mode": "webhook", "title": "Call me" })),
        )
        .await;
    let form_id = app
        .create_workflow(
            &cookie,
            &wait_workflow(json!({
                "mode": "form",
                "title": "More info",
                "fields": form_fields()
            })),
        )
        .await;
    let approval_id = app
        .create_workflow(
            &cookie,
            &approval_workflow("After restart?", "Still here", json!({})),
        )
        .await;

    let duration_run = app
        .run_draft(&cookie, &duration_id, json!({ "order": 1 }))
        .await;
    let until_run = app
        .run_draft(&cookie, &until_id, json!({ "order": 2 }))
        .await;
    let webhook_run = app
        .run_draft(&cookie, &webhook_id, json!({ "order": 3 }))
        .await;
    let form_run = app
        .run_draft(&cookie, &form_id, json!({ "order": 4 }))
        .await;
    let approval_run = app
        .run_draft(&cookie, &approval_id, json!({ "order": 5 }))
        .await;
    for run in [duration_run, until_run, webhook_run, form_run, approval_run] {
        app.wait_waiting(run).await;
    }
    let webhook_path = resume_path(&app, &app.resume_link(&cookie, webhook_run).await);
    let form_path = resume_path(&app, &app.resume_link(&cookie, form_run).await);
    let approval_path = resume_path(&app, &app.resume_link(&cookie, approval_run).await);

    // The app stops, time passes while it is off, and it starts again on the same
    // SQLite file.
    app.stop_services().await;
    app.advance(Duration::from_secs(10));
    app.restart().await;

    let duration_done = app.wait_terminal(duration_run).await;
    assert_eq!(duration_done.run.status, RunStatus::Success);
    assert_eq!(
        step_json(&duration_done, "main_step")["branch"],
        json!("main")
    );
    let until_done = app.wait_terminal(until_run).await;
    assert_eq!(until_done.run.status, RunStatus::Success);
    assert_eq!(step_json(&until_done, "main_step")["branch"], json!("main"));

    // The other waits are still waiting with their original links.
    for run in [webhook_run, form_run, approval_run] {
        assert_eq!(app.load_run(run).await.run.status, RunStatus::Waiting);
    }

    let approval_page = app.get(&approval_path).await;
    assert_eq!(
        approval_page.status,
        axum::http::StatusCode::OK,
        "{}",
        approval_page.text
    );
    assert!(
        approval_page.text.contains("After restart?"),
        "{}",
        approval_page.text
    );

    let approval_done = app
        .call(axum::http::Method::POST, &approval_path)
        .form(&[("decision", "rejected"), ("comment", "after restart")])
        .send()
        .await;
    assert_eq!(
        approval_done.status,
        axum::http::StatusCode::OK,
        "{}",
        approval_done.text
    );
    let state = app.wait_terminal(approval_run).await;
    assert_eq!(state.run.status, RunStatus::Success);
    let output = step_json(&state, "rejected_step");
    assert_eq!(output["branch"], json!("rejected"));
    assert_eq!(
        output["approval"],
        json!({ "decision": "rejected", "comment": "after restart" })
    );

    let form_done = app
        .call(axum::http::Method::POST, &form_path)
        .form(&[("note", "after restart"), ("agree", "1")])
        .send()
        .await;
    assert_eq!(
        form_done.status,
        axum::http::StatusCode::OK,
        "{}",
        form_done.text
    );
    let state = app.wait_terminal(form_run).await;
    assert_eq!(
        step_json(&state, "main_step")["note"],
        json!("after restart")
    );

    let webhook_done = app
        .call(axum::http::Method::POST, &webhook_path)
        .json(json!({ "status": "after" }))
        .send()
        .await;
    assert_eq!(
        webhook_done.status,
        axum::http::StatusCode::OK,
        "{}",
        webhook_done.text
    );
    let state = app.wait_terminal(webhook_run).await;
    assert_eq!(step_json(&state, "main_step")["status"], json!("after"));

    app.stop_services().await;
}

#[tokio::test]
async fn ten_thousand_waiting_timers_do_not_delay_a_due_one() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let id = app
        .create_workflow(
            &cookie,
            &wait_workflow(json!({ "mode": "duration", "duration_ms": 5000 })),
        )
        .await;

    // Baseline: one due timer, no other waiting timers.
    let baseline_run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(baseline_run).await;
    let baseline_due = app.store.list_suspensions(baseline_run).await.unwrap()[0]
        .wake_at
        .unwrap();
    app.wait_sleeping_until(baseline_due).await;
    let started = Instant::now();
    app.advance_to(baseline_due);
    let baseline_state = app.wait_terminal(baseline_run).await;
    assert_eq!(baseline_state.run.status, RunStatus::Success);
    let baseline = started.elapsed();

    // The same wait while the store holds 10,000 other waiting timers. They belong
    // to a separate long wait so the due run itself has only its own steps.
    let owner_id = app
        .create_workflow(
            &cookie,
            &wait_workflow(json!({ "mode": "duration", "duration_ms": 86_400_000 })),
        )
        .await;
    let owner_run = app
        .run_draft(&cookie, &owner_id, json!({ "order": 3 }))
        .await;
    app.wait_waiting(owner_run).await;
    let owner_due = app.store.list_suspensions(owner_run).await.unwrap()[0]
        .wake_at
        .unwrap();
    let far = owner_due + TimeDelta::hours(24);
    for index in 0..10_000u32 {
        app.add_future_suspension(
            owner_run,
            index,
            far + TimeDelta::milliseconds(i64::from(index)),
        )
        .await;
    }
    let many_run = app.run_draft(&cookie, &id, json!({ "order": 2 })).await;
    app.wait_waiting(many_run).await;
    let due = app.store.list_suspensions(many_run).await.unwrap()[0]
        .wake_at
        .unwrap();
    assert!(due < owner_due);
    app.wait_sleeping_until(due).await;
    let started = Instant::now();
    app.advance_to(due);
    let many_state = app.wait_terminal(many_run).await;
    assert_eq!(many_state.run.status, RunStatus::Success);
    let with_many = started.elapsed();

    println!(
        "due timer wake latency: baseline {baseline:?}, with 10,000 waiting timers {with_many:?}"
    );
    assert!(
        with_many <= baseline + Duration::from_millis(250),
        "10,000 waiting timers delayed the due one: baseline {baseline:?}, with 10,000 {with_many:?}"
    );
    assert!(
        with_many < Duration::from_secs(2),
        "the due timer took too long: {with_many:?}"
    );
}
