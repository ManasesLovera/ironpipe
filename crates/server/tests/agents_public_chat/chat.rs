//! Visitor sessions, history, streaming, cancellation, and escaping.

use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderName, Method, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};

use crate::support::{Reply, Runner, TestApp, call, id, model, requests, say};

fn path(agent: &Value, rest: &str) -> String {
    format!("/agent/{}{rest}", agent["slug"].as_str().unwrap())
}

async fn send(
    app: &TestApp,
    agent: &Value,
    headers: &[(HeaderName, String)],
    message: &str,
) -> Reply {
    let reply = app
        .send(
            Method::POST,
            &path(agent, "/message"),
            headers,
            Some(json!({ "message": message })),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text);
    reply
}

fn cookie(reply: &Reply) -> Vec<(HeaderName, String)> {
    let value = reply.headers[header::SET_COOKIE].to_str().unwrap();
    vec![(header::COOKIE, value.split(';').next().unwrap().to_owned())]
}

async fn sessions(app: &TestApp, agent: &Value) -> Vec<Value> {
    let path = format!("/api/agents/{}/sessions", id(agent));
    app.get(&path).await["sessions"].as_array().unwrap().clone()
}

/// Starts a message and leaves its stream unread.
async fn open(app: &TestApp, agent: &Value, server: &wiremock::MockServer) -> axum::body::Body {
    let response = app
        .raw(
            Method::POST,
            &path(agent, "/message"),
            &[],
            Some(json!({ "message": "hi" }).to_string().into_bytes()),
        )
        .await;
    while requests(server).await.is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    response.into_body()
}

#[tokio::test]
async fn a_visitor_keeps_one_session_and_sees_its_history() {
    let app = TestApp::new().await;
    let server = model(vec![say("First answer."), say("Second answer.")]).await;
    let config = json!({ "welcome_message": "Ask me **anything**.", "title": "Support" });
    let agent = app.web_agent(&server, config).await;

    let fresh = app.send(Method::GET, &path(&agent, ""), &[], None).await;
    assert!(
        fresh
            .text
            .contains("<h1 class=\"agent-title\">Support</h1>")
    );
    assert!(fresh.text.contains("<strong>anything</strong>"));
    assert!(!fresh.headers.contains_key(header::SET_COOKIE));
    assert!(sessions(&app, &agent).await.is_empty());

    let first = send(&app, &agent, &[], "first question").await;
    let set = first.headers[header::SET_COOKIE].to_str().unwrap();
    for part in ["HttpOnly", "SameSite=Lax", "Path=/agent/helper"] {
        assert!(set.contains(part), "{set}");
    }
    let cookie = cookie(&first);
    let second = send(&app, &agent, &cookie, "second question").await;
    assert!(!second.headers.contains_key(header::SET_COOKIE));

    let stored = sessions(&app, &agent).await;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0]["channel"], "web");
    let key = stored[0]["session_key"].as_str().unwrap();
    let visitor = key.strip_prefix("web:").unwrap();
    assert!(cookie[0].1.contains(visitor));
    let prompt = requests(&server).await[1]["messages"].to_string();
    assert!(prompt.contains("First answer."), "{prompt}");

    let reload = app
        .send(Method::GET, &path(&agent, ""), &cookie, None)
        .await;
    let positions: Vec<usize> = [
        "first question",
        "First answer.",
        "second question",
        "Second answer.",
    ]
    .iter()
    .map(|text| reload.text.find(text).expect(text))
    .collect();
    assert!(positions.is_sorted());

    // A cookie with another signature is a new visitor.
    let (name_and_id, _) = cookie[0].1.split_once('.').unwrap();
    let forged = vec![(header::COOKIE, format!("{name_and_id}.{}", "0".repeat(64)))];
    let page = app
        .send(Method::GET, &path(&agent, ""), &forged, None)
        .await;
    assert!(!page.text.contains("first question"));
    let reply = send(&app, &agent, &forged, "third").await;
    assert!(reply.headers.contains_key(header::SET_COOKIE));
    assert_eq!(sessions(&app, &agent).await.len(), 2);
}

#[tokio::test]
async fn events_arrive_in_order_and_tool_text_stays_out_of_history() {
    let app = TestApp::new()
        .await
        .with_runner(Arc::new(Runner::default()));
    let server = model(vec![call("lookup", "{}"), say("Found it.")]).await;
    let mut agent = app.web_agent(&server, json!({})).await;
    let draft = json!({
        "format": 1, "name": "Lookup",
        "settings": { "timezone": "UTC", "timeout_ms": 300_000, "error_workflow": null, "save_runs": "all" },
        "nodes": [{ "id": "start", "type": "trigger.manual", "type_version": 1, "name": "Start",
            "position": { "x": 0.0, "y": 0.0 }, "params": {} }],
        "edges": [],
    });
    let workflow = app.post("/api/workflows", json!({ "draft": draft })).await;
    let publish = format!("/api/workflows/{}/publish", id(&workflow));
    app.post(&publish, json!({ "name": "v1", "description": "" }))
        .await;
    agent["tools"] = json!([{ "kind": "workflow", "name": "lookup",
        "workflow_id": workflow["id"], "trigger_node": "start", "enabled": true }]);
    let agent = app.save(&agent).await.json;

    let reply = send(&app, &agent, &[], "find it").await;
    assert_eq!(reply.headers[header::CONTENT_TYPE], "text/event-stream");
    let events = reply.events();
    let kinds: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["tool_start", "tool_end", "text", "done"]);
    assert_eq!(events[1]["ok"], true);
    assert_eq!(events[3]["message"]["content"], "Found it.");
    assert_eq!(events[3]["model"], "test-model");
    assert_eq!(events[3]["usage"]["tokens_in"], 20);

    let page = app
        .send(Method::GET, &path(&agent, ""), &cookie(&reply), None)
        .await;
    assert_eq!(page.text.matches("class=\"bubble assistant\">").count(), 2);
    assert!(page.text.contains("<p>Found it.</p>"));
}

#[tokio::test]
async fn user_and_model_text_is_escaped() {
    let app = TestApp::new().await;
    let answer = "<script>alert(1)</script> [go](javascript:alert(2)) **<img src=x>**";
    let server = model(vec![say(answer)]).await;
    let config = json!({ "title": "<script>title</script>" });
    let agent = app.web_agent(&server, config).await;

    let reply = send(&app, &agent, &[], "</textarea><script>bad()</script>").await;
    assert!(!reply.text.contains('<'), "{}", reply.text);
    assert_eq!(reply.events().last().unwrap()["message"]["content"], answer);

    let page = app
        .send(Method::GET, &path(&agent, ""), &cookie(&reply), None)
        .await;
    for raw in [
        "<script>alert",
        "<script>bad",
        "<script>title",
        "<img src=x>",
        "href=\"javascript",
    ] {
        assert!(!page.text.contains(raw), "{raw}");
    }
    assert!(page.text.contains("&lt;script&gt;bad()"));
    assert!(page.text.contains("<strong>&lt;img src=x&gt;</strong>"));
    let widget = app
        .send(Method::GET, &path(&agent, "/widget.js"), &[], None)
        .await;
    assert!(!widget.text.contains("<script>"));
}

#[tokio::test]
async fn a_disconnect_cancels_the_turn() {
    let app = TestApp::new().await;
    let server = model(vec![say("late").set_delay(Duration::from_secs(600))]).await;
    let agent = app.web_agent(&server, json!({})).await;
    drop(open(&app, &agent, &server).await);

    let session = sessions(&app, &agent).await[0].clone();
    let path = format!("/api/agents/{}/sessions/{}", id(&agent), id(&session));
    for _ in 0..400 {
        let messages = app.get(&path).await["messages"].clone();
        if messages[1]["error"] == "The request was cancelled." {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the turn was not cancelled");
}

#[tokio::test]
async fn a_reply_that_takes_too_long_ends_with_an_error() {
    let app = TestApp::new().await;
    let server = model(vec![say("late").set_delay(Duration::from_secs(600))]).await;
    let agent = app.web_agent(&server, json!({})).await;
    let body = open(&app, &agent, &server).await;

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(66)).await;
    let bytes = body.collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains(r#""type":"error""#), "{text}");
    assert!(text.contains("took too long"), "{text}");
}
