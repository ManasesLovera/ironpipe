use std::collections::BTreeMap;

use axum::http::{Method, StatusCode};
use ironpipe_core::{
    Clock, RunId, RunMode, RunStatus,
    store::{NewRun, RunStore},
};
use serde_json::json;

use crate::support::{
    HeldServer, SseConnection, SseFrame, TestApp, http_workflow, open_events, set_workflow,
};

async fn start_manual(app: &TestApp, cookie: &str, workflow_id: &str) -> RunId {
    let response = app
        .call(Method::POST, &format!("/api/workflows/{workflow_id}/run"))
        .session(cookie)
        .json(json!({ "input": [{ "json": { "message": "hi" } }] }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text);
    response.json["run_id"].as_str().unwrap().parse().unwrap()
}

#[tokio::test]
async fn finished_run_stream_gives_a_snapshot_and_closes() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow_id = app.seed_workflow(set_workflow("Done", "hi")).await;
    let run_id = start_manual(&app, &cookie, &workflow_id.to_string()).await;
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);

    let response = open_events(&app, &cookie, run_id, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("cache-control")
            .and_then(|value| value.to_str().ok()),
        Some("no-cache")
    );
    let mut stream = SseConnection::new(response);
    let event = stream.next_event().await.expect("snapshot event");
    assert_eq!(event.event, "snapshot");
    let data = event.check_shape();
    assert_eq!(data["run_id"], json!(run_id.to_string()));
    assert_eq!(data["status"], json!("success"));
    assert_eq!(data["id"], json!(0));
    let steps = data["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["node_id"], json!("start"));
    assert_eq!(steps[0]["status"], json!("success"));
    assert_eq!(steps[0]["item_counts"], json!({ "main": 1 }));
    assert_eq!(steps[1]["node_id"], json!("set"));
    assert_eq!(steps[1]["status"], json!("success"));
    assert_eq!(steps[1]["item_counts"], json!({ "main": 1 }));
    assert!(steps[0].get("input").is_none());
    assert!(steps[0].get("output").is_none());
    assert!(steps[0].get("logs").is_none());
    assert!(steps[0].get("duration_ms").is_some());
    assert!(steps[0].get("error").is_some());
    // The stream closes right after the snapshot.
    assert!(stream.next_frame().await.is_none());

    let missing = open_events(&app, &cookie, RunId::new(), None).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn live_stream_emits_events_then_closes_after_run_finished() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mut held = HeldServer::start().await;
    let workflow_id = app.seed_workflow(http_workflow("Live", &held.url)).await;
    let run_id = start_manual(&app, &cookie, &workflow_id.to_string()).await;
    held.wait_started().await;

    let response = open_events(&app, &cookie, run_id, None).await;
    let mut stream = SseConnection::new(response);
    let snapshot = stream.next_event().await.expect("snapshot");
    assert_eq!(snapshot.event, "snapshot");
    let data = snapshot.check_shape();
    assert_eq!(data["status"], json!("running"));
    let steps = data["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["node_id"], json!("start"));
    assert_eq!(steps[0]["status"], json!("success"));
    assert_eq!(steps[1]["node_id"], json!("call"));
    assert_eq!(steps[1]["status"], json!("running"));
    let snapshot_id = snapshot.id.unwrap();

    held.release();
    let mut last_id = snapshot_id;
    let mut saw_step_finished = false;
    let finished = loop {
        let event = stream.next_event().await.expect("event before finish");
        let data = event.check_shape().clone();
        let id = event.id.unwrap();
        assert!(
            id > last_id,
            "event ids must increase: {id} after {last_id}"
        );
        last_id = id;
        match event.event.as_str() {
            "step_finished" => {
                assert_eq!(data["node_id"], json!("call"));
                assert_eq!(data["status"], json!("success"));
                assert_eq!(data["item_counts"], json!({ "main": 1 }));
                assert!(data.get("duration_ms").is_some());
                assert!(data.get("error").is_some());
                saw_step_finished = true;
            }
            "run_finished" => break data,
            other => panic!("unexpected event {other}: {data}"),
        }
    };
    assert!(saw_step_finished);
    assert_eq!(finished["status"], json!("success"));
    assert_eq!(finished["error"], json!(null));
    assert!(stream.next_frame().await.is_none());
}

#[tokio::test]
async fn reconnecting_after_a_disconnect_ends_with_the_final_state() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mut held = HeldServer::start().await;
    let workflow_id = app
        .seed_workflow(http_workflow("Reconnect", &held.url))
        .await;
    let run_id = start_manual(&app, &cookie, &workflow_id.to_string()).await;
    held.wait_started().await;

    let response = open_events(&app, &cookie, run_id, None).await;
    let mut first = SseConnection::new(response);
    let snapshot = first.next_event().await.expect("first snapshot");
    let data = snapshot.check_shape();
    assert_eq!(data["status"], json!("running"));
    let first_id = snapshot.id.unwrap();
    // Disconnect before the run ends.
    drop(first);

    held.release();
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);

    let response = open_events(&app, &cookie, run_id, Some(first_id)).await;
    let mut second = SseConnection::new(response);
    let snapshot = second.next_event().await.expect("second snapshot");
    assert_eq!(snapshot.event, "snapshot");
    assert_eq!(snapshot.id, Some(first_id));
    let data = snapshot.check_shape();
    assert_eq!(data["status"], json!("success"));
    let steps = data["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["status"], json!("success"));
    assert_eq!(steps[1]["status"], json!("success"));
    assert_eq!(steps[1]["node_id"], json!("call"));
    assert!(second.next_frame().await.is_none());
}

#[tokio::test]
async fn a_reconnect_event_id_skips_older_events_and_still_reaches_final_state() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mut held = HeldServer::start().await;
    let workflow_id = app
        .seed_workflow(http_workflow("Skipping", &held.url))
        .await;
    let run_id = start_manual(&app, &cookie, &workflow_id.to_string()).await;
    held.wait_started().await;

    // Pretend the client already saw every event up to a much higher ID.
    let response = open_events(&app, &cookie, run_id, Some(10_000)).await;
    let mut stream = SseConnection::new(response);
    let snapshot = stream.next_event().await.expect("snapshot");
    assert_eq!(snapshot.id, Some(10_000));
    let data = snapshot.check_shape();
    assert_eq!(data["status"], json!("running"));

    held.release();
    // All buffered events have IDs below the reconnect ID, so they are skipped;
    // when the channel closes the stream still delivers the final snapshot.
    let final_snapshot = stream.next_event().await.expect("final snapshot");
    assert_eq!(final_snapshot.event, "snapshot");
    assert_eq!(final_snapshot.id, Some(10_000));
    let data = final_snapshot.check_shape();
    assert_eq!(data["status"], json!("success"));
    assert_eq!(data["steps"][1]["status"], json!("success"));
    assert!(stream.next_frame().await.is_none());
}

#[tokio::test]
async fn cancelling_a_live_run_emits_run_finished_cancelled() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mut held = HeldServer::start().await;
    let workflow_id = app
        .seed_workflow(http_workflow("Cancel live", &held.url))
        .await;
    let run_id = start_manual(&app, &cookie, &workflow_id.to_string()).await;
    held.wait_started().await;

    let response = open_events(&app, &cookie, run_id, None).await;
    let mut stream = SseConnection::new(response);
    let snapshot = stream.next_event().await.expect("snapshot");
    assert_eq!(snapshot.check_shape()["status"], json!("running"));

    let cancel = app
        .call(Method::POST, &format!("/api/runs/{run_id}/cancel"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(cancel.status, StatusCode::NO_CONTENT);

    let finished = loop {
        let event = stream.next_event().await.expect("event before finish");
        if event.event == "run_finished" {
            break event.check_shape().clone();
        }
    };
    assert_eq!(finished["status"], json!("cancelled"));
    assert_eq!(finished["error"], json!(null));
    assert!(stream.next_frame().await.is_none());
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Cancelled);
    held.release();
}

#[tokio::test]
async fn a_slow_client_does_not_slow_down_the_run() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mut held = HeldServer::start().await;
    let workflow_id = app
        .seed_workflow(http_workflow("Slow client", &held.url))
        .await;
    let run_id = start_manual(&app, &cookie, &workflow_id.to_string()).await;
    held.wait_started().await;

    // Open the stream and never read from its body.
    let response = open_events(&app, &cookie, run_id, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    held.release();
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);
    drop(response);
}

#[tokio::test(start_paused = true)]
async fn a_queued_run_stream_sends_heartbeats() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow_id = app.seed_workflow(set_workflow("Queued", "x")).await;
    let run_id = RunId::new();
    app.store
        .create_run(NewRun {
            id: run_id,
            workflow_id,
            version_id: None,
            definition: set_workflow("Queued", "x"),
            trigger_node: "start".to_owned(),
            mode: RunMode::Manual,
            input: Vec::new(),
            target_node: None,
            reuse: BTreeMap::new(),
            parent: None,
            dedupe_key: None,
            created_at: app.clock.now(),
        })
        .await
        .unwrap();

    let response = open_events(&app, &cookie, run_id, None).await;
    let mut stream = SseConnection::new(response);
    let snapshot = stream.next_event().await.expect("snapshot");
    assert_eq!(snapshot.check_shape()["status"], json!("queued"));

    let frame = stream.next_frame().await.expect("heartbeat");
    assert!(
        matches!(frame, SseFrame::Comment),
        "expected a heartbeat comment: {frame:?}"
    );
    let frame = stream.next_frame().await.expect("another heartbeat");
    assert!(matches!(frame, SseFrame::Comment));
}

#[tokio::test]
async fn a_slow_client_that_lags_gets_a_fresh_final_snapshot() {
    use ironpipe_core::{NodeSpec, testkit::WorkflowBuilder};

    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mut held = HeldServer::start().await;
    let script = |id: &str| {
        NodeSpec::new(id, "action.script").with_params(json!({
            "mode": "all",
            "code": "for (let i = 0; i < 1200; i++) console.log('line ' + i); return $items;"
        }))
    };
    let workflow = WorkflowBuilder::new("Lagged")
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(
            NodeSpec::new("call", "action.http")
                .with_params(json!({ "method": "GET", "url": held.url })),
        )
        .spec(script("log1"))
        .spec(script("log2"))
        .edge("start", "call")
        .edge("call", "log1")
        .edge("log1", "log2")
        .build();
    let workflow_id = app.seed_workflow(workflow).await;
    let run_id = start_manual(&app, &cookie, &workflow_id.to_string()).await;
    held.wait_started().await;

    let response = open_events(&app, &cookie, run_id, None).await;
    let mut stream = SseConnection::new(response);
    let snapshot = stream.next_event().await.expect("snapshot");
    assert_eq!(snapshot.check_shape()["status"], json!("running"));

    // Do not read the stream while the run produces more events than the buffer.
    held.release();
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);

    let snapshot = stream.next_event().await.expect("fresh snapshot");
    assert_eq!(snapshot.event, "snapshot");
    let data = snapshot.check_shape();
    assert_eq!(data["status"], json!("success"));
    let steps = data["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 4);
    assert_eq!(steps[3]["node_id"], json!("log2"));
    assert_eq!(steps[3]["status"], json!("success"));
    assert!(stream.next_frame().await.is_none());
}
