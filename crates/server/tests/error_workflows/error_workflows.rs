use std::time::Duration;

use ironpipe_core::{NodeError, RunError, RunMode, RunStatus, WorkflowId};
use serde_json::json;

use crate::helpers::{
    create_draft, error_run_summaries, error_workflow_definition,
    failing_error_workflow_definition, publish_workflow, restart_state, run_failure,
    seed_failed_published_run, seed_run, source_definition, start_server, timestamp,
    wait_all_terminal, wait_error_runs,
};
use crate::support::TestApp;

#[tokio::test]
async fn failed_published_run_starts_error_workflow_once_with_details() {
    let app = TestApp::new().await;
    let (error_workflow_id, error_version) =
        crate::helpers::publish_new(&app, error_workflow_definition("Alerts")).await;

    let (source_id, failed) =
        seed_failed_published_run(&app, "Checkout", Some(error_workflow_id)).await;
    let failed_id = failed.run.run.id;
    let ended_at = failed.run.ended_at.unwrap();

    let server = start_server(&app.state).await;
    let summaries = wait_error_runs(&app, 1).await;
    assert_eq!(summaries.len(), 1);
    let error_run = app.wait_terminal(summaries[0].id).await;

    assert_eq!(error_run.run.status, RunStatus::Success);
    assert_eq!(error_run.run.run.mode, RunMode::Error);
    assert_eq!(error_run.run.run.workflow_id, error_workflow_id);
    assert_eq!(error_run.run.run.version_id, Some(error_version));
    assert_eq!(error_run.run.run.trigger_node, "caught");
    assert_eq!(
        error_run.run.run.dedupe_key,
        Some(format!("error:{failed_id}"))
    );
    assert_eq!(error_run.run.run.parent, None);

    let payload = &error_run.run.run.input[0].json;
    assert_eq!(payload["workflow"]["id"], json!(source_id.to_string()));
    assert_eq!(payload["workflow"]["name"], json!("Checkout"));
    assert_eq!(payload["run_id"], json!(failed_id.to_string()));
    assert_eq!(
        payload["run_url"],
        json!(format!("{}/runs/{failed_id}", app.origin()))
    );
    assert_eq!(payload["failed_step"], json!("charge"));
    assert_eq!(payload["message"], json!("The card was declined."));
    assert_eq!(payload["error_code"], json!("card_declined"));
    assert_eq!(payload["time"], json!(timestamp(&ended_at)));
    assert_eq!(payload["skipped_failures"], json!(0));

    // A later tick must not start a second error run for the same failure.
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(error_run_summaries(&app).await.len(), 1);
    server.stop().await;
}

#[tokio::test]
async fn manual_cancelled_and_error_runs_do_not_start_error_workflows() {
    let app = TestApp::new().await;
    let error_workflow_id = {
        let error_workflow = error_workflow_definition("Catch all");
        let (id, _) = crate::helpers::publish_new(&app, error_workflow).await;
        id
    };

    let manual_definition = source_definition("Manual source", Some(error_workflow_id));
    let manual_source = app.seed_workflow(manual_definition.clone()).await;
    let manual_failed = seed_run(
        &app,
        manual_source,
        manual_definition,
        RunMode::Manual,
        RunStatus::Failed,
        Some(run_failure("step", "boom", "Manual failed.")),
    )
    .await;
    app.clock.advance(Duration::from_secs(1));
    assert!(manual_failed.steps.is_empty());

    let published_definition = source_definition("Cancelled source", Some(error_workflow_id));
    let cancelled_source = app.seed_workflow(published_definition.clone()).await;
    seed_run(
        &app,
        cancelled_source,
        published_definition,
        RunMode::Published,
        RunStatus::Cancelled,
        None,
    )
    .await;
    app.clock.advance(Duration::from_secs(1));

    let error_definition = source_definition("Error source", Some(error_workflow_id));
    let error_source = app.seed_workflow(error_definition.clone()).await;
    let seeded_error = seed_run(
        &app,
        error_source,
        error_definition,
        RunMode::Error,
        RunStatus::Failed,
        Some(run_failure("step", "loop", "Error workflow failed.")),
    )
    .await;
    let seeded_error_id = seeded_error.run.run.id;
    app.clock.advance(Duration::from_secs(1));

    let test_definition = source_definition("Test source", Some(error_workflow_id));
    let test_source = app.seed_workflow(test_definition.clone()).await;
    seed_run(
        &app,
        test_source,
        test_definition,
        RunMode::Test,
        RunStatus::Failed,
        Some(run_failure("step", "boom", "Test failed.")),
    )
    .await;
    app.clock.advance(Duration::from_secs(1));

    // A published failure processed after the excluded runs proves they were skipped.
    let (_sentinel_source, sentinel) =
        seed_failed_published_run(&app, "Sentinel", Some(error_workflow_id)).await;
    let sentinel_id = sentinel.run.run.id;

    let server = start_server(&app.state).await;
    let mut summaries = Vec::new();
    for _ in 0..4000 {
        summaries = error_run_summaries(&app).await;
        if summaries.iter().any(|summary| {
            summary.id != seeded_error_id && summary.workflow_id == error_workflow_id
        }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(summaries.len(), 2, "only the sentinel starts an error run");
    let sentinel_summary = summaries
        .iter()
        .find(|summary| summary.id != seeded_error_id)
        .expect("sentinel error run");
    let sentinel_run = app.wait_terminal(sentinel_summary.id).await;
    assert_eq!(
        sentinel_run.run.run.input[0].json["run_id"],
        json!(sentinel_id.to_string())
    );
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(error_run_summaries(&app).await.len(), 2);
    server.stop().await;
}

#[tokio::test]
async fn failing_error_workflow_cannot_loop() {
    let app = TestApp::new().await;
    let loop_id = WorkflowId::new();
    let loop_definition = failing_error_workflow_definition("Broken error workflow", Some(loop_id));
    publish_workflow(&app, loop_id, loop_definition).await;

    let catch_id = {
        let definition = error_workflow_definition("Sentinel catch");
        let (id, _) = crate::helpers::publish_new(&app, definition).await;
        id
    };

    let (_source_id, _failed) = seed_failed_published_run(&app, "Source", Some(loop_id)).await;

    let server = start_server(&app.state).await;
    let first = wait_error_runs(&app, 1).await;
    assert_eq!(first.len(), 1);
    let loop_run = app.wait_terminal(first[0].id).await;
    assert_eq!(loop_run.run.status, RunStatus::Failed);
    assert_eq!(loop_run.run.run.workflow_id, loop_id);
    assert_eq!(loop_run.run.run.mode, RunMode::Error);

    // The broken error workflow failed. If failures of error workflows started
    // error workflows, more runs would follow. A later published failure marks a
    // full processing pass.
    app.clock.advance(Duration::from_secs(1));
    let (_sentinel_source, sentinel) =
        seed_failed_published_run(&app, "After loop", Some(catch_id)).await;
    let sentinel_id = sentinel.run.run.id;
    let summaries = wait_error_runs(&app, 2).await;
    let runs = wait_all_terminal(&app, &summaries).await;
    assert_eq!(runs.len(), 2);
    let loop_runs = runs
        .iter()
        .filter(|state| state.run.run.workflow_id == loop_id)
        .count();
    assert_eq!(
        loop_runs, 1,
        "the error workflow must not trigger another one"
    );
    assert!(
        runs.iter()
            .any(|state| state.run.run.input[0].json["run_id"] == json!(sentinel_id.to_string()))
    );
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(error_run_summaries(&app).await.len(), 2);
    server.stop().await;
}

#[tokio::test]
async fn failures_of_two_error_workflows_cannot_loop_through_each_other() {
    let app = TestApp::new().await;
    let first_id = WorkflowId::new();
    let second_id = WorkflowId::new();
    publish_workflow(
        &app,
        first_id,
        failing_error_workflow_definition("Broken first", Some(second_id)),
    )
    .await;
    publish_workflow(
        &app,
        second_id,
        failing_error_workflow_definition("Broken second", Some(first_id)),
    )
    .await;
    let (catch_id, _) = crate::helpers::publish_new(&app, error_workflow_definition("Catch")).await;

    let (_source_id, _failed) = seed_failed_published_run(&app, "Source", Some(first_id)).await;

    let server = start_server(&app.state).await;
    let first = wait_error_runs(&app, 1).await;
    let first_run = app.wait_terminal(first[0].id).await;
    assert_eq!(first_run.run.status, RunStatus::Failed);
    assert_eq!(first_run.run.run.workflow_id, first_id);
    assert_eq!(first_run.run.run.mode, RunMode::Error);

    // A later published failure marks a full processing pass. The failure of the first
    // error workflow must not have started the second one, nor itself again.
    app.clock.advance(Duration::from_secs(1));
    let (_sentinel_source, sentinel) =
        seed_failed_published_run(&app, "After loop", Some(catch_id)).await;
    let sentinel_id = sentinel.run.run.id;
    let summaries = wait_error_runs(&app, 2).await;
    let runs = wait_all_terminal(&app, &summaries).await;
    assert_eq!(runs.len(), 2);
    assert!(
        runs.iter()
            .all(|state| state.run.run.workflow_id != second_id),
        "the failing error workflow must not start the other error workflow"
    );
    assert_eq!(
        runs.iter()
            .filter(|state| state.run.run.workflow_id == first_id)
            .count(),
        1,
        "the failing error workflow must not start itself again"
    );
    assert!(
        runs.iter()
            .any(|state| state.run.run.input[0].json["run_id"] == json!(sentinel_id.to_string()))
    );
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(error_run_summaries(&app).await.len(), 2);
    server.stop().await;
}

#[tokio::test]
async fn restart_does_not_duplicate_an_error_run_and_handles_new_failures() {
    let app = TestApp::new().await;
    let (error_workflow_id, _) =
        crate::helpers::publish_new(&app, error_workflow_definition("Catch")).await;
    let (source_id, failed) =
        seed_failed_published_run(&app, "Flaky", Some(error_workflow_id)).await;
    let failed_id = failed.run.run.id;

    let server = start_server(&app.state).await;
    let summaries = wait_error_runs(&app, 1).await;
    assert_eq!(summaries.len(), 1);
    app.wait_terminal(summaries[0].id).await;
    server.stop().await;

    let restarted = restart_state(&app).await;
    let server = start_server(&restarted).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(error_run_summaries(&app).await.len(), 1);

    // A new failure of the same workflow still starts its error workflow.
    app.clock.advance(Duration::from_secs(1));
    let definition = source_definition("Flaky", Some(error_workflow_id));
    let second = seed_run(
        &app,
        source_id,
        definition,
        RunMode::Published,
        RunStatus::Failed,
        Some(RunError {
            node_id: Some("charge".to_owned()),
            error: NodeError::new("card_declined", "Again."),
        }),
    )
    .await;
    let second_id = second.run.run.id;
    let summaries = wait_error_runs(&app, 2).await;
    let runs = wait_all_terminal(&app, &summaries).await;
    assert_eq!(runs.len(), 2);
    assert!(
        runs.iter()
            .any(|state| { state.run.run.input[0].json["run_id"] == json!(failed_id.to_string()) })
    );
    assert!(
        runs.iter()
            .any(|state| { state.run.run.input[0].json["run_id"] == json!(second_id.to_string()) })
    );
    server.stop().await;
}

#[tokio::test]
async fn repeated_failures_are_throttled_and_skipped_ones_are_counted() {
    let app = TestApp::new().await;
    let (error_workflow_id, _) =
        crate::helpers::publish_new(&app, error_workflow_definition("Catch")).await;
    let source_definition = source_definition("Flaky", Some(error_workflow_id));
    let source_id = app.seed_workflow(source_definition.clone()).await;

    let mut failed_ids = Vec::new();
    for index in 0..6 {
        app.clock.advance(Duration::from_secs(1));
        let state = seed_run(
            &app,
            source_id,
            source_definition.clone(),
            RunMode::Published,
            RunStatus::Failed,
            Some(RunError {
                node_id: Some("charge".to_owned()),
                error: NodeError::new("fail", format!("Failure {index}.")),
            }),
        )
        .await;
        failed_ids.push(state.run.run.id);
    }

    let server = start_server(&app.state).await;
    let summaries = wait_error_runs(&app, 5).await;
    let runs = wait_all_terminal(&app, &summaries).await;
    for state in &runs {
        assert_eq!(state.run.run.input[0].json["skipped_failures"], json!(0));
        assert_ne!(
            state.run.run.input[0].json["run_id"],
            json!(failed_ids[5].to_string()),
            "the sixth failure inside the window must be skipped"
        );
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        error_run_summaries(&app).await.len(),
        5,
        "only five notifications fit in the window"
    );
    // After the window, the next failure starts an error run that counts the one skipped.
    app.clock.advance(Duration::from_secs(11 * 60));
    let seventh = seed_run(
        &app,
        source_id,
        source_definition,
        RunMode::Published,
        RunStatus::Failed,
        Some(RunError {
            node_id: Some("charge".to_owned()),
            error: NodeError::new("fail", "Failure after the window."),
        }),
    )
    .await;
    let seventh_id = seventh.run.run.id;
    let summaries = wait_error_runs(&app, 6).await;
    assert_eq!(summaries.len(), 6);
    let runs = wait_all_terminal(&app, &summaries).await;
    let last = runs
        .iter()
        .find(|state| state.run.run.input[0].json["run_id"] == json!(seventh_id.to_string()))
        .expect("the run after the window started its error workflow");
    assert_eq!(last.run.run.input[0].json["skipped_failures"], json!(1));
    for state in &runs {
        if state.run.run.input[0].json["run_id"] != json!(seventh_id.to_string()) {
            assert_eq!(state.run.run.input[0].json["skipped_failures"], json!(0));
        }
    }
    server.stop().await;
}

#[tokio::test]
async fn missing_or_unpublished_error_workflow_is_skipped_without_blocking_others() {
    let app = TestApp::new().await;
    let unpublished_id = WorkflowId::new();
    create_draft(
        &app,
        unpublished_id,
        error_workflow_definition("Draft catch"),
    )
    .await;
    let (_missing_source, _) =
        seed_failed_published_run(&app, "Points to draft", Some(unpublished_id)).await;
    let (_absent_source, _) =
        seed_failed_published_run(&app, "Points nowhere", Some(WorkflowId::new())).await;
    app.clock.advance(Duration::from_secs(1));
    let (catch_id, _) = crate::helpers::publish_new(&app, error_workflow_definition("Catch")).await;
    let (_good_source, _) = seed_failed_published_run(&app, "Good", Some(catch_id)).await;

    let server = start_server(&app.state).await;
    let summaries = wait_error_runs(&app, 1).await;
    let runs = wait_all_terminal(&app, &summaries).await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run.run.workflow_id, catch_id);
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(error_run_summaries(&app).await.len(), 1);
    server.stop().await;
}
