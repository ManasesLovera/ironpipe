//! Response modes, publishing, failure replies, and the wait limit.

use std::time::Duration;

use axum::http::{Method, StatusCode};
use ironpipe_core::{LogLevel, RunId, RunMode, RunStatus};
use serde_json::json;

use crate::support::{
    HeldServer, TestApp, create_workflow, create_workflow_and_publish, edge, node, publish,
    set_greeting_params, webhook_params, webhook_set_workflow, workflow,
};

fn respond_workflow(
    name: &str,
    path: &str,
    response_mode: &str,
    respond_params: serde_json::Value,
) -> serde_json::Value {
    workflow(
        name,
        vec![
            node(
                "hook",
                "trigger.webhook",
                webhook_params(path, json!({ "response_mode": response_mode })),
            ),
            node("respond", "action.respond", respond_params),
        ],
        vec![edge("hook", "respond")],
    )
}

#[tokio::test]
async fn immediate_mode_returns_202_and_starts_the_run() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let id = create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow("Immediate", "immediate-mode", json!({})),
    )
    .await;
    assert!(!id.is_empty());

    let response = app
        .call(Method::POST, "/hook/immediate-mode")
        .json(json!({ "hello": "world" }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text);
    let run_id: RunId = response.json["run_id"].as_str().unwrap().parse().unwrap();
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);
    assert_eq!(stored.run.run.mode, RunMode::Published);
}

#[tokio::test]
async fn publishing_and_unpublishing_take_effect_immediately() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let draft = webhook_set_workflow("Lifecycle", "publish-live", json!({}));
    let id = create_workflow(&app, &cookie, draft).await;

    let before = app
        .call(Method::POST, "/hook/publish-live")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(before.status, StatusCode::NOT_FOUND);
    assert_eq!(before.error_code(), "not_found");

    let published = publish(&app, &cookie, &id).await;
    assert_eq!(published.status, StatusCode::OK, "{}", published.text);
    let live = app
        .call(Method::POST, "/hook/publish-live")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(live.status, StatusCode::ACCEPTED, "{}", live.text);

    let unpublished = app
        .call(Method::POST, &format!("/api/workflows/{id}/unpublish"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(
        unpublished.status,
        StatusCode::NO_CONTENT,
        "{}",
        unpublished.text
    );
    let gone = app
        .call(Method::POST, "/hook/publish-live")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND, "{}", gone.text);
    assert_eq!(gone.error_code(), "not_found");

    let republished = publish(&app, &cookie, &id).await;
    assert_eq!(republished.status, StatusCode::OK, "{}", republished.text);
    let live_again = app
        .call(Method::POST, "/hook/publish-live")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(
        live_again.status,
        StatusCode::ACCEPTED,
        "{}",
        live_again.text
    );
}

#[tokio::test]
async fn last_step_mode_returns_the_last_output() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow(
            "Last step",
            "last-step-mode",
            json!({ "response_mode": "last_step" }),
        ),
    )
    .await;

    let response = app
        .call(Method::POST, "/hook/last-step-mode")
        .json(json!({ "x": 1 }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert_eq!(response.json["greeting"], json!("hi"));
    assert_eq!(response.json["method"], json!("POST"));
    assert_eq!(response.json["body"], json!({ "x": 1 }));
}

#[tokio::test]
async fn respond_step_supports_every_body_kind() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let cases = [
        (
            "respond-json",
            json!({
                "status": 201,
                "headers": [{ "name": "X-Test", "value": "yes" }],
                "body_type": "json",
                "body_json": { "ok": true },
            }),
            StatusCode::CREATED,
            "application/json",
            "{\"ok\":true}",
        ),
        (
            "respond-text",
            json!({
                "status": 200,
                "body_type": "text",
                "body_text": "hello",
            }),
            StatusCode::OK,
            "text/plain; charset=utf-8",
            "hello",
        ),
        (
            "respond-empty",
            json!({
                "status": 204,
                "body_type": "empty",
            }),
            StatusCode::NO_CONTENT,
            "",
            "",
        ),
    ];

    for (path, params, expected_status, expected_type, expected_text) in cases {
        create_workflow_and_publish(
            &app,
            &cookie,
            respond_workflow(path, path, "respond_step", params),
        )
        .await;
        let response = app
            .call(Method::POST, &format!("/hook/{path}"))
            .json(json!({}))
            .send()
            .await;
        assert_eq!(
            response.status, expected_status,
            "{path}: {}",
            response.text
        );
        assert_eq!(
            response.header("content-type"),
            if expected_type.is_empty() {
                None
            } else {
                Some(expected_type)
            },
            "{path}"
        );
        assert_eq!(response.text, expected_text, "{path}");
    }

    // JSON response headers keep the configured values.
    create_workflow_and_publish(
        &app,
        &cookie,
        respond_workflow(
            "respond-header",
            "respond-header",
            "respond_step",
            json!({
                "status": 200,
                "headers": [{ "name": "X-Test", "value": "yes" }],
                "body_type": "text",
                "body_text": "ok",
            }),
        ),
    )
    .await;
    let response = app
        .call(Method::POST, "/hook/respond-header")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    assert_eq!(response.header("x-test"), Some("yes"));

    // Unsafe response headers are dropped by both the step and the server.
    create_workflow_and_publish(
        &app,
        &cookie,
        respond_workflow(
            "respond-unsafe-headers",
            "respond-unsafe-headers",
            "respond_step",
            json!({
                "status": 200,
                "headers": [
                    { "name": "Set-Cookie", "value": "ironpipe_session=evil" },
                    { "name": "Content-Length", "value": "999" },
                    { "name": "Connection", "value": "close" },
                    { "name": "X-Ok", "value": "yes" }
                ],
                "body_type": "text",
                "body_text": "ok",
            }),
        ),
    )
    .await;
    let response = app
        .call(Method::POST, "/hook/respond-unsafe-headers")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    assert_eq!(response.text, "ok");
    assert_eq!(response.header("x-ok"), Some("yes"));
    assert!(response.header("set-cookie").is_none());
    assert_ne!(response.header("content-length"), Some("999"));
}

#[tokio::test]
async fn respond_step_redirects_and_defaults_to_found() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    create_workflow_and_publish(
        &app,
        &cookie,
        respond_workflow(
            "Redirect explicit",
            "redirect-explicit",
            "respond_step",
            json!({
                "status": 302,
                "body_type": "redirect",
                "redirect_url": "https://example.com/next",
            }),
        ),
    )
    .await;
    let explicit = app
        .call(Method::POST, "/hook/redirect-explicit")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(explicit.status, StatusCode::FOUND, "{}", explicit.text);
    assert_eq!(
        explicit.header("location"),
        Some("https://example.com/next")
    );
    assert!(explicit.text.is_empty());

    create_workflow_and_publish(
        &app,
        &cookie,
        respond_workflow(
            "Redirect default",
            "redirect-default",
            "respond_step",
            json!({
                "body_type": "redirect",
                "redirect_url": "/thanks",
            }),
        ),
    )
    .await;
    let default = app
        .call(Method::POST, "/hook/redirect-default")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(default.status, StatusCode::FOUND, "{}", default.text);
    assert_eq!(default.header("location"), Some("/thanks"));
}

#[tokio::test]
async fn first_respond_step_wins_and_later_ones_warn() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let draft = workflow(
        "Twice",
        vec![
            node(
                "hook",
                "trigger.webhook",
                webhook_params("first-wins", json!({ "response_mode": "respond_step" })),
            ),
            node(
                "first",
                "action.respond",
                json!({
                    "status": 200,
                    "headers": [{ "name": "X-Run", "value": "{{ $run.id }}" }],
                    "body_type": "text",
                    "body_text": "first",
                }),
            ),
            node(
                "second",
                "action.respond",
                json!({
                    "status": 201,
                    "body_type": "text",
                    "body_text": "second",
                }),
            ),
        ],
        vec![edge("hook", "first"), edge("first", "second")],
    );
    create_workflow_and_publish(&app, &cookie, draft).await;

    let response = app
        .call(Method::POST, "/hook/first-wins")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    assert_eq!(response.text, "first");
    let run_id: RunId = response.header("x-run").unwrap().parse().unwrap();
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);
    let second = stored
        .steps
        .iter()
        .find(|step| step.node_id == "second")
        .expect("second respond step");
    assert_eq!(second.status, ironpipe_core::StepStatus::Success);
    assert!(
        second.logs.iter().any(|entry| entry.level == LogLevel::Warn
            && entry.message.contains("already sent a response")),
        "missing warning: {:?}",
        second.logs
    );
}

#[tokio::test]
async fn run_ending_without_a_response_gives_a_clear_error() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let draft = workflow(
        "No response",
        vec![
            node(
                "hook",
                "trigger.webhook",
                webhook_params("no-response", json!({ "response_mode": "respond_step" })),
            ),
            node("set", "logic.set", set_greeting_params("done")),
        ],
        vec![edge("hook", "set")],
    );
    create_workflow_and_publish(&app, &cookie, draft).await;
    let response = app
        .call(Method::POST, "/hook/no-response")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(
        response.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "{}",
        response.text
    );
    assert_eq!(response.error_code(), "no_response");
    assert!(
        response.json["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("without sending a response")),
        "{}",
        response.text
    );
    let run_id: RunId = response.json["error"]["run_id"]
        .as_str()
        .expect("run_id")
        .parse()
        .unwrap();
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);

    let failed = workflow(
        "Failed respond",
        vec![
            node(
                "hook",
                "trigger.webhook",
                webhook_params("failed-run", json!({ "response_mode": "respond_step" })),
            ),
            node(
                "stop",
                "logic.stop",
                json!({ "message": "secret internal detail", "code": "stopped" }),
            ),
        ],
        vec![edge("hook", "stop")],
    );
    create_workflow_and_publish(&app, &cookie, failed).await;
    let response = app
        .call(Method::POST, "/hook/failed-run")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(
        response.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "{}",
        response.text
    );
    assert_eq!(response.error_code(), "run_failed");
    assert_eq!(
        response.json["error"]["message"],
        json!("The workflow failed.")
    );
    assert!(!response.text.contains("secret internal detail"));
    let run_id: RunId = response.json["error"]["run_id"]
        .as_str()
        .expect("run_id")
        .parse()
        .unwrap();
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Failed);
}

#[tokio::test]
async fn wait_limit_returns_202_with_run_id() {
    for mode in ["last_step", "respond_step"] {
        let app = TestApp::new().await;
        let cookie = app.setup().await;
        let mut held = HeldServer::start().await;
        let path = format!("wait-limit-{mode}");
        let draft = workflow(
            "Slow",
            vec![
                node(
                    "hook",
                    "trigger.webhook",
                    webhook_params(&path, json!({ "response_mode": mode })),
                ),
                node(
                    "call",
                    "action.http",
                    json!({ "method": "GET", "url": held.url }),
                ),
            ],
            vec![edge("hook", "call")],
        );
        create_workflow_and_publish(&app, &cookie, draft).await;

        let request = app
            .call(Method::POST, &format!("/hook/{path}"))
            .json(json!({}))
            .send();
        let advance = async {
            held.wait_started().await;
            app.clock.advance(Duration::from_secs(30));
        };
        let (response, ()) = tokio::join!(request, advance);
        assert_eq!(
            response.status,
            StatusCode::ACCEPTED,
            "{mode}: {}",
            response.text
        );
        let run_id: RunId = response.json["run_id"]
            .as_str()
            .expect("run_id")
            .parse()
            .unwrap();
        held.release();
        let stored = app.wait_terminal(run_id).await;
        assert_eq!(stored.run.status, RunStatus::Success, "{mode}");
    }
}
