//! Shared request builders for the workflow API tests.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::support::{TestApp, TestResponse};

/// An app with an owner signed in, and its session cookie.
pub async fn app() -> (TestApp, String) {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    (app, cookie)
}

fn settings() -> Value {
    json!({
        "timezone": "UTC",
        "timeout_ms": 300_000,
        "error_workflow": null,
        "save_runs": "all",
    })
}

/// A complete workflow that uses only a manual trigger and a Set step.
pub fn manual_workflow(name: &str) -> Value {
    json!({
        "format": 1,
        "name": name,
        "settings": settings(),
        "nodes": [
            {
                "id": "start",
                "type": "trigger.manual",
                "type_version": 1,
                "name": "Start",
                "position": { "x": 0.0, "y": 0.0 },
                "params": {},
            },
            {
                "id": "set",
                "type": "logic.set",
                "type_version": 1,
                "name": "Set",
                "position": { "x": 200.0, "y": 0.0 },
                "params": { "mode": "add_replace", "fields": [] },
            },
        ],
        "edges": [{ "from": "start", "output": "main", "to": "set", "input": "main" }],
    })
}

/// A valid workflow with one webhook trigger on `path`.
pub fn webhook_workflow(name: &str, path: &str) -> Value {
    json!({
        "format": 1,
        "name": name,
        "settings": settings(),
        "nodes": [
            {
                "id": "hook",
                "type": "trigger.webhook",
                "type_version": 1,
                "name": "Hook",
                "position": { "x": 0.0, "y": 0.0 },
                "params": {
                    "path": path,
                    "method": "POST",
                    "authentication": "none",
                    "response_mode": "immediate",
                },
            },
        ],
        "edges": [],
    })
}

/// An incomplete draft: no name and no trigger. Saving is allowed; publishing is not.
pub fn incomplete_workflow() -> Value {
    json!({
        "format": 1,
        "name": "",
        "settings": settings(),
        "nodes": [],
        "edges": [],
    })
}

/// A valid workflow that references two credential types: `basic` and `telegram`.
pub fn credentialed_workflow(name: &str, path: &str) -> Value {
    json!({
        "format": 1,
        "name": name,
        "settings": settings(),
        "nodes": [
            {
                "id": "hook",
                "type": "trigger.webhook",
                "type_version": 1,
                "name": "Hook",
                "position": { "x": 0.0, "y": 0.0 },
                "params": {
                    "path": path,
                    "method": "POST",
                    "authentication": "basic",
                    "auth_credential": "cred-basic-1",
                    "response_mode": "immediate",
                },
            },
            {
                "id": "bot",
                "type": "trigger.telegram",
                "type_version": 1,
                "name": "Bot",
                "position": { "x": 0.0, "y": 200.0 },
                "params": { "credential": "cred-telegram-1" },
            },
        ],
        "edges": [],
    })
}

pub async fn create(app: &TestApp, cookie: &str, draft: Value) -> Value {
    let response = app
        .call(Method::POST, "/api/workflows")
        .session(cookie)
        .json(json!({ "draft": draft }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text);
    response.json
}

pub async fn save(
    app: &TestApp,
    cookie: &str,
    id: &str,
    revision: u64,
    draft: Value,
) -> TestResponse {
    app.call(Method::PUT, &format!("/api/workflows/{id}"))
        .session(cookie)
        .json(json!({ "revision": revision, "draft": draft }))
        .send()
        .await
}

pub async fn read(app: &TestApp, cookie: &str, id: &str) -> TestResponse {
    app.call(Method::GET, &format!("/api/workflows/{id}"))
        .session(cookie)
        .send()
        .await
}

pub async fn publish_with(app: &TestApp, cookie: &str, id: &str, body: Value) -> TestResponse {
    app.call(Method::POST, &format!("/api/workflows/{id}/publish"))
        .session(cookie)
        .json(body)
        .send()
        .await
}

pub async fn publish(app: &TestApp, cookie: &str, id: &str, name: &str) -> TestResponse {
    publish_with(
        app,
        cookie,
        id,
        json!({ "name": name, "description": "A test version" }),
    )
    .await
}

/// The webhook paths in a draft, by node ID.
pub fn webhook_paths(draft: &Value) -> Vec<(String, String)> {
    draft["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|node| {
            let path = node["params"]["path"].as_str()?.to_owned();
            Some((node["id"].as_str().unwrap_or("").to_owned(), path))
        })
        .collect()
}
