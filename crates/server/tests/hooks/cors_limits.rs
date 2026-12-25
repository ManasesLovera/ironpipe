//! CORS settings and per-path rate limits.

use std::time::Duration;

use axum::http::{HeaderName, Method, StatusCode};
use serde_json::json;

use crate::support::{
    TestApp, create_workflow_and_publish, node, webhook_params, webhook_set_workflow, workflow,
};

const ACCESS_CONTROL_REQUEST_METHOD: HeaderName =
    HeaderName::from_static("access-control-request-method");
const ACCESS_CONTROL_REQUEST_HEADERS: HeaderName =
    HeaderName::from_static("access-control-request-headers");
const ACCESS_CONTROL_ALLOW_METHODS: &str = "access-control-allow-methods";
const ACCESS_CONTROL_ALLOW_HEADERS: &str = "access-control-allow-headers";
const ACCESS_CONTROL_MAX_AGE: &str = "access-control-max-age";
const ACCESS_CONTROL_ALLOW_ORIGIN: &str = "access-control-allow-origin";

/// Matches `RATE_LIMIT_MAX` in `routes/hooks.rs`.
const RATE_LIMIT_MAX: usize = 60;

fn trigger_only_workflow(name: &str, path: &str) -> serde_json::Value {
    workflow(
        name,
        vec![node(
            "hook",
            "trigger.webhook",
            webhook_params(path, json!({})),
        )],
        vec![],
    )
}

#[tokio::test]
async fn cors_allows_configured_origins_and_answers_preflight() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow(
            "CORS",
            "cors-origins",
            json!({ "cors_origins": "https://app.example, https://other.example" }),
        ),
    )
    .await;

    let preflight = app
        .call(Method::OPTIONS, "/hook/cors-origins")
        .origin("https://app.example")
        .header(ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .header(ACCESS_CONTROL_REQUEST_HEADERS, "content-type, x-api-key")
        .send()
        .await;
    assert_eq!(
        preflight.status,
        StatusCode::NO_CONTENT,
        "{}",
        preflight.text
    );
    assert_eq!(
        preflight.header(ACCESS_CONTROL_ALLOW_ORIGIN),
        Some("https://app.example")
    );
    assert_eq!(
        preflight
            .header(ACCESS_CONTROL_ALLOW_METHODS)
            .map(|value| value.contains("POST")),
        Some(true)
    );
    assert!(
        preflight
            .header(ACCESS_CONTROL_ALLOW_HEADERS)
            .is_some_and(|value| value.contains("content-type") && value.contains("x-api-key"))
    );
    assert_eq!(preflight.header(ACCESS_CONTROL_MAX_AGE), Some("600"));
    assert!(
        preflight
            .header("vary")
            .is_some_and(|value| value.contains("Origin"))
    );

    let actual = app
        .call(Method::POST, "/hook/cors-origins")
        .origin("https://other.example")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(actual.status, StatusCode::ACCEPTED, "{}", actual.text);
    assert_eq!(
        actual.header(ACCESS_CONTROL_ALLOW_ORIGIN),
        Some("https://other.example")
    );
    assert!(
        actual
            .header("vary")
            .is_some_and(|value| value.contains("Origin"))
    );

    // A disallowed origin gets no CORS headers and a clear preflight error.
    let denied = app
        .call(Method::OPTIONS, "/hook/cors-origins")
        .origin("https://evil.example")
        .header(ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .send()
        .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    assert_eq!(denied.error_code(), "origin_not_allowed");
    assert!(denied.header(ACCESS_CONTROL_ALLOW_ORIGIN).is_none());

    let denied_actual = app
        .call(Method::POST, "/hook/cors-origins")
        .origin("https://evil.example")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(
        denied_actual.status,
        StatusCode::ACCEPTED,
        "{}",
        denied_actual.text
    );
    assert!(denied_actual.header(ACCESS_CONTROL_ALLOW_ORIGIN).is_none());

    // Without an Origin header no CORS header is sent.
    let plain = app
        .call(Method::POST, "/hook/cors-origins")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(plain.status, StatusCode::ACCEPTED, "{}", plain.text);
    assert!(plain.header(ACCESS_CONTROL_ALLOW_ORIGIN).is_none());

    // CORS is off when no origins are configured.
    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow("No CORS", "cors-none", json!({})),
    )
    .await;
    let off = app
        .call(Method::OPTIONS, "/hook/cors-none")
        .origin("https://app.example")
        .header(ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .send()
        .await;
    assert_eq!(off.status, StatusCode::FORBIDDEN);
    assert_eq!(off.error_code(), "origin_not_allowed");
    assert!(off.header(ACCESS_CONTROL_ALLOW_ORIGIN).is_none());

    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow(
            "Wildcard CORS",
            "cors-wildcard",
            json!({ "cors_origins": "*" }),
        ),
    )
    .await;
    let wildcard = app
        .call(Method::OPTIONS, "/hook/cors-wildcard")
        .origin("https://any.example")
        .header(ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .send()
        .await;
    assert_eq!(wildcard.status, StatusCode::NO_CONTENT);
    assert_eq!(wildcard.header(ACCESS_CONTROL_ALLOW_ORIGIN), Some("*"));
    let wildcard_actual = app
        .call(Method::POST, "/hook/cors-wildcard")
        .origin("https://any.example")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(wildcard_actual.status, StatusCode::ACCEPTED);
    assert_eq!(
        wildcard_actual.header(ACCESS_CONTROL_ALLOW_ORIGIN),
        Some("*")
    );
}

#[tokio::test]
async fn rate_limit_is_per_path_and_resets_after_the_window() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    create_workflow_and_publish(&app, &cookie, trigger_only_workflow("Limited", "limit-a")).await;
    create_workflow_and_publish(
        &app,
        &cookie,
        trigger_only_workflow("Not limited", "limit-b"),
    )
    .await;

    for index in 0..RATE_LIMIT_MAX {
        let response = app
            .call(Method::POST, "/hook/limit-a")
            .json(json!({}))
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::ACCEPTED,
            "request {index}: {}",
            response.text
        );
    }
    let limited = app
        .call(Method::POST, "/hook/limit-a")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.error_code(), "rate_limited");
    assert!(
        limited
            .header("retry-after")
            .and_then(|value| value.parse::<u64>().ok())
            .is_some_and(|seconds| seconds >= 1)
    );

    // Another path has its own bucket.
    let other = app
        .call(Method::POST, "/hook/limit-b")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(other.status, StatusCode::ACCEPTED, "{}", other.text);

    // After the window ends the path is allowed again.
    app.clock.advance(Duration::from_secs(60));
    let reset = app
        .call(Method::POST, "/hook/limit-a")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(reset.status, StatusCode::ACCEPTED, "{}", reset.text);
}
