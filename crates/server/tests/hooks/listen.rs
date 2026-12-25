//! Test listening: one draft event, expiry, cancellation, and validation.

use std::time::Duration;

use axum::http::{HeaderName, Method, StatusCode};
use chrono::{DateTime, Utc};
use ironpipe_core::{RunId, RunMode};
use serde_json::json;

use crate::support::{TestApp, create_credential, create_workflow, node, webhook_params, workflow};

fn expires_at(response: &crate::support::TestResponse) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(response.json["expires_at"].as_str().expect("expires_at"))
        .expect("RFC 3339 time")
        .with_timezone(&Utc)
}

fn trigger_only_draft(name: &str, path: &str, extra: serde_json::Value) -> serde_json::Value {
    workflow(
        name,
        vec![node("hook", "trigger.webhook", webhook_params(path, extra))],
        vec![],
    )
}

async fn listen(
    app: &TestApp,
    cookie: &str,
    id: &str,
    body: serde_json::Value,
) -> crate::support::TestResponse {
    app.call(Method::POST, &format!("/api/workflows/{id}/listen"))
        .session(cookie)
        .json(body)
        .send()
        .await
}

#[tokio::test]
async fn listen_runs_the_draft_once_and_stops() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let id = create_workflow(
        &app,
        &cookie,
        trigger_only_draft("Listen", "listen-one", json!({})),
    )
    .await;

    let started = listen(&app, &cookie, &id, json!({ "trigger_node": "hook" })).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text);
    let expected_url = format!("{}/hook-test/listen-one", app.origin());
    assert_eq!(started.json["url"], json!(expected_url));
    assert_eq!(
        expires_at(&started),
        app.now() + chrono::Duration::seconds(120)
    );

    // Unpublished drafts do not answer on the published hook route.
    let unpublished = app
        .call(Method::POST, "/hook/listen-one")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(unpublished.status, StatusCode::NOT_FOUND);

    // A wrong method is rejected without consuming the listener.
    let wrong_method = app.call(Method::GET, "/hook-test/listen-one").send().await;
    assert_eq!(wrong_method.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(wrong_method.error_code(), "method_not_allowed");

    let event = app
        .call(Method::POST, "/hook-test/listen-one?q=1")
        .json(json!({ "hello": "world" }))
        .send()
        .await;
    assert_eq!(event.status, StatusCode::ACCEPTED, "{}", event.text);
    let run_id: RunId = event.json["run_id"].as_str().unwrap().parse().unwrap();
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, ironpipe_core::RunStatus::Success);
    assert_eq!(stored.run.run.mode, RunMode::Test);
    assert_eq!(stored.run.run.version_id, None);
    assert_eq!(stored.run.run.workflow_id.to_string(), id);
    assert_eq!(stored.run.run.trigger_node, "hook");
    let hook = stored
        .steps
        .iter()
        .find(|step| step.node_id == "hook")
        .expect("trigger step");
    let item = &hook.output.as_ref().expect("trigger output")["main"][0].json;
    assert_eq!(item["body"], json!({ "hello": "world" }));
    assert_eq!(item["query"], json!({ "q": "1" }));

    // The listener is consumed by one event.
    let second = app
        .call(Method::POST, "/hook-test/listen-one")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(second.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn listen_expires_after_120_seconds() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let first = create_workflow(
        &app,
        &cookie,
        trigger_only_draft("Almost expired", "listen-119", json!({})),
    )
    .await;
    let started = listen(&app, &cookie, &first, json!({ "trigger_node": "hook" })).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text);
    app.clock.advance(Duration::from_secs(119));
    let alive = app
        .call(Method::POST, "/hook-test/listen-119")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(alive.status, StatusCode::ACCEPTED, "{}", alive.text);

    let second = create_workflow(
        &app,
        &cookie,
        trigger_only_draft("Expired", "listen-expired", json!({})),
    )
    .await;
    let started = listen(&app, &cookie, &second, json!({ "trigger_node": "hook" })).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text);
    app.clock.advance(Duration::from_secs(120));
    let expired = app
        .call(Method::POST, "/hook-test/listen-expired")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(expired.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn listen_is_cancellable() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let id = create_workflow(
        &app,
        &cookie,
        trigger_only_draft("Cancel", "listen-cancel", json!({})),
    )
    .await;
    let started = listen(&app, &cookie, &id, json!({ "trigger_node": "hook" })).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text);

    let stopped = app
        .call(Method::DELETE, &format!("/api/workflows/{id}/listen"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(stopped.status, StatusCode::NO_CONTENT, "{}", stopped.text);
    let gone = app
        .call(Method::POST, "/hook-test/listen-cancel")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    // Stopping again is harmless.
    let again = app
        .call(Method::DELETE, &format!("/api/workflows/{id}/listen"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(again.status, StatusCode::NO_CONTENT);

    let missing = app
        .call(
            Method::DELETE,
            "/api/workflows/00000000-0000-7000-8000-000000000000/listen",
        )
        .session(&cookie)
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.error_code(), "not_found");
}

#[tokio::test]
async fn listen_validates_workflow_trigger_and_auth() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let unauthenticated = app
        .call(
            Method::POST,
            "/api/workflows/00000000-0000-7000-8000-000000000000/listen",
        )
        .json(json!({ "trigger_node": "hook" }))
        .send()
        .await;
    assert_eq!(unauthenticated.status, StatusCode::UNAUTHORIZED);
    assert_eq!(unauthenticated.error_code(), "unauthenticated");

    let unknown = listen(
        &app,
        &cookie,
        "00000000-0000-7000-8000-000000000000",
        json!({ "trigger_node": "hook" }),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.error_code(), "not_found");

    let manual = create_workflow(
        &app,
        &cookie,
        workflow(
            "Manual",
            vec![node("start", "trigger.manual", json!({}))],
            vec![],
        ),
    )
    .await;
    let no_webhook = listen(&app, &cookie, &manual, json!({})).await;
    assert_eq!(no_webhook.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(no_webhook.error_code(), "validation_failed");
    assert_eq!(
        no_webhook.json["error"]["issues"][0]["path"],
        json!("trigger_node")
    );

    let no_path = create_workflow(
        &app,
        &cookie,
        workflow(
            "No path",
            vec![node(
                "hook",
                "trigger.webhook",
                json!({
                    "method": "POST",
                    "authentication": "none",
                    "response_mode": "immediate",
                }),
            )],
            vec![],
        ),
    )
    .await;
    let missing_path = listen(&app, &cookie, &no_path, json!({ "trigger_node": "hook" })).await;
    assert_eq!(missing_path.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        missing_path.json["error"]["issues"][0]["path"],
        json!("path")
    );

    let invalid_path = create_workflow(
        &app,
        &cookie,
        trigger_only_draft("Invalid path", "bad path", json!({})),
    )
    .await;
    let bad_path = listen(
        &app,
        &cookie,
        &invalid_path,
        json!({ "trigger_node": "hook" }),
    )
    .await;
    assert_eq!(bad_path.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad_path.json["error"]["issues"][0]["path"], json!("path"));

    let wrong_node = listen(
        &app,
        &cookie,
        &invalid_path,
        json!({ "trigger_node": "nope" }),
    )
    .await;
    assert_eq!(wrong_node.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        wrong_node.json["error"]["issues"][0]["path"],
        json!("trigger_node")
    );
}

#[tokio::test]
async fn listen_applies_trigger_authentication_without_consuming_on_failure() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let credential_id = create_credential(
        &app,
        &cookie,
        "Listen header",
        "header",
        json!({ "name": "X-Api-Key", "value": "listen-token" }),
    )
    .await;
    let draft = trigger_only_draft(
        "Protected listen",
        "listen-auth",
        json!({
            "authentication": "header",
            "header_credential": credential_id,
        }),
    );
    let id = create_workflow(&app, &cookie, draft).await;
    let started = listen(&app, &cookie, &id, json!({ "trigger_node": "hook" })).await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.text);

    let missing = app
        .call(Method::POST, "/hook-test/listen-auth")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::UNAUTHORIZED);
    assert_eq!(missing.error_code(), "unauthorized");

    let wrong = app
        .call(Method::POST, "/hook-test/listen-auth")
        .header(HeaderName::from_static("x-api-key"), "wrong")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);

    let ok = app
        .call(Method::POST, "/hook-test/listen-auth")
        .header(HeaderName::from_static("x-api-key"), "listen-token")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(ok.status, StatusCode::ACCEPTED, "{}", ok.text);
}
