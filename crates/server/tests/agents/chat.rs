use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};
use wiremock::ResponseTemplate;

use crate::support::{AI_KEY, Runner, TestApp, call, id, model, requests, say};

fn chat(agent: &Value) -> String {
    format!("/api/agents/{}/chat", id(agent))
}

fn kinds(events: &[Value]) -> Vec<&str> {
    events.iter().map(|e| e["type"].as_str().unwrap()).collect()
}

/// Adds a workflow tool named `lookup` to the agent. Its workflow runs `steps` after
/// a manual trigger.
async fn with_tool(app: &TestApp, agent: &mut Value, step: Option<(&str, Value)>) {
    let mut draft = json!({
        "format": 1,
        "name": "Lookup",
        "settings": {
            "timezone": "UTC", "timeout_ms": 300_000,
            "error_workflow": null, "save_runs": "all",
        },
        "nodes": [{
            "id": "start", "type": "trigger.manual", "type_version": 1, "name": "Start",
            "position": { "x": 0.0, "y": 0.0 }, "params": {},
        }],
        "edges": [],
    });
    if let Some((kind, params)) = step {
        draft["nodes"].as_array_mut().unwrap().push(json!({
            "id": "step", "type": kind, "type_version": 1, "name": "Step",
            "position": { "x": 200.0, "y": 0.0 }, "params": params,
        }));
        draft["edges"] =
            json!([{ "from": "start", "output": "main", "to": "step", "input": "main" }]);
    }
    let workflow = app.post("/api/workflows", json!({ "draft": draft })).await;
    let publish = format!("/api/workflows/{}/publish", id(&workflow));
    app.post(&publish, json!({ "name": "v1", "description": "" }))
        .await;
    agent["tools"] = json!([{
        "kind": "workflow", "name": "lookup", "workflow_id": workflow["id"],
        "trigger_node": "start", "enabled": true,
    }]);
    let saved = app.save(agent).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    *agent = saved.json;
}

#[tokio::test]
async fn a_workflow_tool_runs_in_the_engine_and_events_are_ordered() {
    let app = TestApp::new().await;
    let server = model(vec![call("lookup", r#"{"order":"A7"}"#), say("Found it.")]).await;
    let mut agent = app.ready_agent(&server).await;
    with_tool(&app, &mut agent, None).await;

    let reply = app
        .api(
            Method::POST,
            &chat(&agent),
            Some(json!({ "message": "  find A7  ", "session": "abc" })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text);
    assert_eq!(reply.headers[header::CONTENT_TYPE], "text/event-stream");
    assert_eq!(reply.headers[header::CACHE_CONTROL], "no-cache");
    assert_eq!(reply.headers["x-accel-buffering"], "no");
    let events = reply.events();
    assert_eq!(kinds(&events), ["tool_start", "tool_end", "text", "done"]);
    assert_eq!(events[1]["ok"], true, "{events:?}");
    assert_eq!(events[3]["message"]["content"], "Found it.");
    assert_eq!(events[3]["model"], "test-model");
    assert_eq!(
        events[3]["usage"],
        json!({ "tokens_in": 20, "tokens_out": 10 })
    );
    // The run's output went back to the model.
    let second = requests(&server).await[1].to_string();
    assert!(second.contains("A7"), "{second}");

    let base = format!("/api/agents/{}", id(&agent));
    let listed = app
        .get(&format!("{base}/sessions?channel=test&limit=1"))
        .await;
    assert_eq!(listed["total"], 1);
    let session = &listed["sessions"][0];
    assert_eq!(session["session_key"], "test:abc");
    assert_eq!(session["message_count"], 4);
    let path = format!("{base}/sessions/{}", id(session));
    let detail = app.get(&path).await;
    assert_eq!(&detail["session"], session);
    assert_eq!(detail["messages"][0]["content"], "find A7");
    assert_eq!(detail["messages"][3]["role"], "assistant");
    assert_eq!(app.get(&base).await["usage"]["today"]["tokens_in"], 20);
    assert_eq!(
        app.get(&format!("{base}/sessions?channel=api")).await["total"],
        0
    );

    for query in ["limit=0", "limit=201", "offset=-1"] {
        let reply = app
            .api(Method::GET, &format!("{base}/sessions?{query}"), None)
            .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{query}");
    }
    let deleted = app.api(Method::DELETE, &path, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert_eq!(
        app.api(Method::GET, &path, None).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_replaced_runner_receives_the_tool_call() {
    let app = TestApp::new().await;
    let server = model(vec![call("lookup", "{}"), say("done")]).await;
    let mut agent = app.ready_agent(&server).await;
    with_tool(&app, &mut agent, None).await;
    let runner = Arc::new(Runner::default());
    let app = app.with_runner(runner.clone());
    app.api(
        Method::POST,
        &chat(&agent),
        Some(json!({ "message": "go" })),
    )
    .await;
    assert_eq!(runner.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_failed_workflow_tells_the_model_the_step_and_code_only() {
    let app = TestApp::new().await;
    let server = model(vec![call("lookup", "{}"), say("sorry")]).await;
    let mut agent = app.ready_agent(&server).await;
    let stop = json!({ "message": "private detail", "code": "missing_data" });
    with_tool(&app, &mut agent, Some(("logic.stop", stop))).await;
    let reply = app
        .api(
            Method::POST,
            &chat(&agent),
            Some(json!({ "message": "go" })),
        )
        .await;
    assert_eq!(reply.events()[1]["ok"], false, "{}", reply.text);
    let second = requests(&server).await[1].to_string();
    assert!(second.contains("step step (missing_data)"), "{second}");
    assert!(!second.contains("private detail"), "{second}");
}

#[tokio::test]
async fn a_disconnect_cancels_the_run_of_a_tool() {
    let app = TestApp::new().await;
    let server = model(vec![call("lookup", "{}")]).await;
    let mut agent = app.ready_agent(&server).await;
    let wait = json!({ "mode": "webhook" });
    with_tool(&app, &mut agent, Some(("logic.wait", wait))).await;
    let response = app
        .raw(
            Method::POST,
            &chat(&agent),
            &app.owner(),
            Some(json!({ "message": "go" }).to_string().into_bytes()),
        )
        .await;
    let run_status = async || app.get("/api/runs").await["runs"][0]["status"].clone();
    let reach = async |status: &str| {
        for _ in 0..400 {
            if run_status().await == status {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the run is {}, not {status}", run_status().await);
    };
    reach("waiting").await;
    drop(response);
    reach("cancelled").await;
}

#[tokio::test]
async fn errors_come_before_the_stream_or_as_an_event() {
    let app = TestApp::new().await;
    let unset = app.agent("Unset").await;
    let reply = app
        .api(
            Method::POST,
            &chat(&unset),
            Some(json!({ "message": "hi" })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reply.issue_paths(), ["model.primary"]);

    let server = model(vec![
        ResponseTemplate::new(400).set_body_string("provider detail"),
    ])
    .await;
    let agent = app.ready_agent(&server).await;
    for message in ["  ".to_owned(), "a".repeat(4_001)] {
        let reply = app
            .api(
                Method::POST,
                &chat(&agent),
                Some(json!({ "message": message })),
            )
            .await;
        assert_eq!(reply.issue_paths(), ["message"], "{}", reply.text);
    }
    let failed = app
        .api(
            Method::POST,
            &chat(&agent),
            Some(json!({ "message": "hi" })),
        )
        .await;
    assert_eq!(kinds(&failed.events()), ["error"]);
    assert!(!failed.text.contains("provider detail"), "{}", failed.text);
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn keys_and_tokens_stay_out_of_responses_and_logs() {
    let log = Log::default();
    let writer = log.clone();
    // Global, so that no test running at the same time can hide a log line from it.
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish(),
    )
    .unwrap();
    let app = TestApp::new().await;
    let failing = ResponseTemplate::new(401).set_body_string(format!("bad key {AI_KEY}"));
    let server = model(vec![failing]).await;
    let agent = app.ready_agent(&server).await;
    let bearer = app.bearer().await;
    let token = bearer[0].1.trim_start_matches("Bearer ").to_owned();

    let body = json!({ "messages": [{ "role": "user", "content": "hi" }] });
    let api = app
        .send(
            Method::POST,
            "/v1/helper/chat/completions",
            &bearer,
            Some(body),
        )
        .await;
    let test = app
        .api(
            Method::POST,
            &chat(&agent),
            Some(json!({ "message": "hi" })),
        )
        .await;
    let detail = app
        .api(Method::GET, &format!("/api/agents/{}", id(&agent)), None)
        .await;
    let logged = String::from_utf8_lossy(&log.0.lock().unwrap()).into_owned();
    assert!(!logged.is_empty());
    for text in [&api.text, &test.text, &detail.text, &logged] {
        assert!(!text.contains(AI_KEY), "{text}");
        assert!(!text.contains(&token), "{text}");
    }
}

#[tokio::test]
async fn a_disconnect_cancels_the_turn_and_stores_its_end() {
    let app = TestApp::new().await;
    let slow = say("late").set_delay(Duration::from_secs(600));
    let server = model(vec![slow]).await;
    let agent = app.ready_agent(&server).await;
    let response = app
        .raw(
            Method::POST,
            &chat(&agent),
            &app.owner(),
            Some(json!({ "message": "hi" }).to_string().into_bytes()),
        )
        .await;
    while requests(&server).await.is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(response);

    let sessions = format!("/api/agents/{}/sessions", id(&agent));
    let session = app.get(&sessions).await["sessions"][0].clone();
    let path = format!("{sessions}/{}", id(&session));
    for _ in 0..400 {
        let messages = app.get(&path).await["messages"].clone();
        if messages[1]["error"] == "The request was cancelled." {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the turn was not cancelled");
}
