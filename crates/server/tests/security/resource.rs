//! Resource exhaustion tests: body limits, rate limits, request timeouts, and
//! script/expression limits.

use std::net::SocketAddr;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use ironpipe_server::ConfigOverrides;
use serde_json::json;

use crate::support::{TestApp, node, webhook_params, workflow};

fn form_draft(path: &str) -> serde_json::Value {
    workflow(
        "Form",
        vec![node(
            "form",
            "trigger.form",
            json!({
                "path": path,
                "title": "Form",
                "description": "",
                "fields": [{
                    "key": "name",
                    "label": "Name",
                    "type": "text",
                    "required": true,
                    "placeholder": "",
                    "options": [],
                }],
                "ending": "message",
                "ending_message": "Thanks",
                "ending_url": "",
                "submit_label": "Send",
            }),
        )],
        vec![],
    )
}

#[tokio::test]
async fn public_routes_enforce_body_limits() {
    // The global limit uses the shared error envelope.
    let small = TestApp::memory_with(ConfigOverrides {
        max_body_bytes: Some(1024),
        ..ConfigOverrides::default()
    })
    .await;
    let cookie = small.setup().await;
    let too_big = small
        .call(Method::POST, "/api/login")
        .json(json!({ "password": "x".repeat(5000) }))
        .send()
        .await;
    assert_eq!(too_big.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(too_big.error_code(), "body_too_large");

    // Webhooks use the global limit and keep the shared error shape.
    let draft = workflow(
        "Hook",
        vec![node(
            "hook",
            "trigger.webhook",
            webhook_params("body-limit", json!({})),
        )],
        vec![],
    );
    small.create_workflow_and_publish(&cookie, draft).await;
    let hook = small
        .call(Method::POST, "/hook/body-limit")
        .raw_body(vec![b'x'; 3000], "text/plain")
        .send()
        .await;
    assert_eq!(hook.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(hook.error_code(), "body_too_large");

    // Forms and resume submissions have their own 64 KiB limit.
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    app.create_workflow_and_publish(&cookie, form_draft("body-limit"))
        .await;
    let form = app
        .call(Method::POST, "/form/body-limit")
        .raw_body(vec![b'a'; 70_000], "application/x-www-form-urlencoded")
        .send()
        .await;
    assert_eq!(form.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", form.text);
    let resume = app
        .call(Method::POST, &format!("/resume/{}", "a".repeat(64)))
        .raw_body(vec![b'a'; 70_000], "application/x-www-form-urlencoded")
        .send()
        .await;
    assert_eq!(
        resume.status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "{}",
        resume.text
    );

    // Chat requests have a 16 KiB limit in the shared format.
    let chat = app
        .call(Method::POST, "/chat/anything/message")
        .raw_body(vec![b'x'; 20_000], "application/json")
        .send()
        .await;
    assert_eq!(chat.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(chat.error_code(), "body_too_large");
    assert_eq!(chat.json["error"]["run_id"], json!(null));
}

#[tokio::test]
async fn webhook_and_form_rate_limits_block_and_recover_per_client() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let draft = workflow(
        "Limited hook",
        vec![node(
            "hook",
            "trigger.webhook",
            webhook_params(
                "limited",
                json!({
                    "authentication": "basic",
                    "auth_credential": "00000000-0000-7000-8000-000000000001",
                }),
            ),
        )],
        vec![],
    );
    app.create_workflow_and_publish(&cookie, draft).await;
    let client = SocketAddr::from(([198, 51, 100, 10], 40000));
    for _ in 0..60 {
        let response = app
            .call(Method::POST, "/hook/limited")
            .with_addr(client)
            .json(json!({}))
            .send()
            .await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    }
    let limited = app
        .call(Method::POST, "/hook/limited")
        .with_addr(client)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.error_code(), "rate_limited");
    assert!(limited.header("retry-after").is_some());
    app.advance(Duration::from_secs(61));
    let after = app
        .call(Method::POST, "/hook/limited")
        .with_addr(client)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED);

    app.create_workflow_and_publish(&cookie, form_draft("limited-form"))
        .await;
    let client = SocketAddr::from(([198, 51, 100, 11], 40000));
    for _ in 0..10 {
        let response = app
            .call(Method::POST, "/form/limited-form")
            .with_addr(client)
            .form(&[("name", "")])
            .send()
            .await;
        assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let limited = app
        .call(Method::POST, "/form/limited-form")
        .with_addr(client)
        .form(&[("name", "")])
        .send()
        .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(limited.header("retry-after").is_some());
    app.advance(Duration::from_secs(61));
    let after = app
        .call(Method::POST, "/form/limited-form")
        .with_addr(client)
        .form(&[("name", "")])
        .send()
        .await;
    assert_eq!(after.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn webhook_rate_limit_table_stays_bounded_across_clients() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let draft = workflow(
        "Map bound hook",
        vec![node(
            "hook",
            "trigger.webhook",
            webhook_params(
                "map-bound",
                json!({
                    "authentication": "basic",
                    "auth_credential": "00000000-0000-7000-8000-000000000001",
                }),
            ),
        )],
        vec![],
    );
    app.create_workflow_and_publish(&cookie, draft).await;

    let target = SocketAddr::from(([198, 51, 100, 30], 40000));
    for _ in 0..60 {
        let response = app
            .call(Method::POST, "/hook/map-bound")
            .with_addr(target)
            .json(json!({}))
            .send()
            .await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    }
    let blocked = app
        .call(Method::POST, "/hook/map-bound")
        .with_addr(target)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);

    // Fill the per-path table past its cap with distinct clients. The table must
    // drop old buckets instead of growing without bound.
    for index in 0..4_200u32 {
        let addr = SocketAddr::from((
            [198, 18, (index / 250) as u8, (index % 250) as u8 + 1],
            40000,
        ));
        let response = app
            .call(Method::POST, "/hook/map-bound")
            .with_addr(addr)
            .json(json!({}))
            .send()
            .await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED, "client {index}");
    }

    let after = app
        .call(Method::POST, "/hook/map-bound")
        .with_addr(target)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(
        after.status,
        StatusCode::UNAUTHORIZED,
        "the bounded table must have dropped the oldest client bucket"
    );
}

#[tokio::test(start_paused = true)]
async fn public_webhook_requests_time_out_on_a_stalled_body() {
    let app = TestApp::memory().await;
    let response = app
        .call(Method::POST, "/hook/stalled")
        .pending_stream_body("application/json")
        .send()
        .await;
    assert_eq!(response.status, StatusCode::REQUEST_TIMEOUT);
}

#[tokio::test]
async fn script_and_expression_limits_stop_infinite_loops_and_allocations() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let timeout = app
        .call(Method::POST, "/api/expressions/preview")
        .session(&cookie)
        .json(json!({ "expression": "{{ (() => { while (true) {} })() }}" }))
        .send()
        .await;
    assert_eq!(timeout.status, StatusCode::OK, "{}", timeout.text);
    assert_eq!(timeout.json["ok"], json!(false), "{}", timeout.text);
    assert!(
        timeout.text.to_lowercase().contains("time"),
        "{}",
        timeout.text
    );

    let memory = app
        .call(Method::POST, "/api/expressions/preview")
        .session(&cookie)
        .json(json!({ "expression": "{{ 'x'.repeat(50_000_000) }}" }))
        .send()
        .await;
    assert_eq!(memory.status, StatusCode::OK, "{}", memory.text);
    assert_eq!(memory.json["ok"], json!(false), "{}", memory.text);

    let output = app
        .call(Method::POST, "/api/expressions/preview")
        .session(&cookie)
        .json(json!({ "expression": "{{ 'x'.repeat(2_000_000) }}" }))
        .send()
        .await;
    assert_eq!(output.status, StatusCode::OK, "{}", output.text);
    assert_eq!(output.json["ok"], json!(false), "{}", output.text);
    assert!(
        output.text.to_lowercase().contains("limit"),
        "{}",
        output.text
    );

    let recursion = app
        .call(Method::POST, "/api/expressions/preview")
        .session(&cookie)
        .json(json!({ "expression": "{{ (function f() { return f(); })() }}" }))
        .send()
        .await;
    assert_eq!(recursion.status, StatusCode::OK, "{}", recursion.text);
    assert_eq!(recursion.json["ok"], json!(false), "{}", recursion.text);

    // A script step producing more than 10 MB fails without saving the output.
    let draft = workflow(
        "Big script",
        vec![
            node("start", "trigger.manual", json!({})),
            node(
                "script",
                "action.script",
                json!({
                    "mode": "all",
                    "code": "return { data: 'x'.repeat(11_000_000) };",
                }),
            ),
        ],
        vec![crate::support::edge("start", "script")],
    );
    let id = app.create_workflow(&cookie, draft).await;
    let run = app.run_draft(&cookie, &id, json!({})).await;
    let detail = app.wait_terminal(&cookie, run).await;
    assert_eq!(detail["status"], json!("failed"), "{detail}");
    let text = detail.to_string();
    assert!(
        text.to_lowercase().contains("limit") || text.to_lowercase().contains("exceeded"),
        "{text}"
    );
    assert!(text.len() < 1_000_000, "the oversized output was stored");
}
