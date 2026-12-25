//! Webhook authentication: none, Basic, header token, and HMAC.

use axum::http::{HeaderName, Method, StatusCode};
use base64::Engine as _;
use hmac::{Hmac, KeyInit as _, Mac};
use ironpipe_core::RunId;
use serde_json::Value;
use sha2::Sha256;

use crate::support::{
    TestApp, create_credential, create_workflow_and_publish, webhook_set_workflow,
};

fn run_id(response: &crate::support::TestResponse) -> RunId {
    response.json["run_id"]
        .as_str()
        .expect("run_id")
        .parse()
        .expect("valid run id")
}

async fn trigger_item(app: &TestApp, run_id: RunId) -> Value {
    let stored = app.wait_terminal(run_id).await;
    let step = stored
        .steps
        .iter()
        .find(|step| step.node_id == "hook")
        .expect("trigger step");
    let output = step.output.as_ref().expect("trigger output");
    Value::Object(output.get("main").expect("main port")[0].json.clone())
}

fn hmac_signature(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key size");
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

#[tokio::test]
async fn basic_authentication_rejects_missing_and_wrong_credentials() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let credential_id = create_credential(
        &app,
        &cookie,
        "Basic",
        "basic",
        serde_json::json!({ "username": "alice", "password": "s3cret" }),
    )
    .await;
    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow(
            "Basic",
            "auth-basic",
            serde_json::json!({
                "authentication": "basic",
                "auth_credential": credential_id,
            }),
        ),
    )
    .await;

    let missing = app
        .call(Method::POST, "/hook/auth-basic")
        .json(serde_json::json!({}))
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::UNAUTHORIZED);
    assert_eq!(missing.error_code(), "unauthorized");
    assert!(
        missing
            .header("www-authenticate")
            .is_some_and(|value| value.starts_with("Basic ")),
        "missing WWW-Authenticate"
    );

    for authorization in [
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("alice:wrong")
        ),
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("bob:s3cret")
        ),
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("alice")
        ),
        "Bearer token".to_owned(),
        "Basic !!!not-base64!!!".to_owned(),
    ] {
        let response = app
            .call(Method::POST, "/hook/auth-basic")
            .header(HeaderName::from_static("authorization"), &authorization)
            .json(serde_json::json!({}))
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::UNAUTHORIZED,
            "{authorization}: {}",
            response.text
        );
        assert_eq!(response.error_code(), "unauthorized");
    }

    let encoded = base64::engine::general_purpose::STANDARD.encode("alice:s3cret");
    let response = app
        .call(Method::POST, "/hook/auth-basic")
        .header(
            HeaderName::from_static("authorization"),
            &format!("Basic {encoded}"),
        )
        .header(HeaderName::from_static("cookie"), "ironpipe_session=evil")
        .header(HeaderName::from_static("x-keep"), "yes")
        .json(serde_json::json!({}))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text);
    let item = trigger_item(&app, run_id(&response)).await;
    let headers = item["headers"].as_object().expect("headers");
    assert!(!headers.contains_key("authorization"));
    assert!(!headers.contains_key("cookie"));
    assert_eq!(headers.get("x-keep").and_then(Value::as_str), Some("yes"));
}

#[tokio::test]
async fn header_token_authentication_checks_and_removes_the_header() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let credential_id = create_credential(
        &app,
        &cookie,
        "Header",
        "header",
        serde_json::json!({ "name": "X-Api-Key", "value": "token-123" }),
    )
    .await;
    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow(
            "Header",
            "auth-header",
            serde_json::json!({
                "authentication": "header",
                "header_credential": credential_id,
            }),
        ),
    )
    .await;

    let missing = app
        .call(Method::POST, "/hook/auth-header")
        .json(serde_json::json!({}))
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::UNAUTHORIZED);
    assert_eq!(missing.error_code(), "unauthorized");
    assert!(missing.header("www-authenticate").is_none());

    let wrong = app
        .call(Method::POST, "/hook/auth-header")
        .header(HeaderName::from_static("x-api-key"), "not-the-token")
        .json(serde_json::json!({}))
        .send()
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.error_code(), "unauthorized");

    let response = app
        .call(Method::POST, "/hook/auth-header")
        .header(HeaderName::from_static("x-api-key"), "token-123")
        .header(HeaderName::from_static("authorization"), "Bearer other")
        .header(HeaderName::from_static("cookie"), "ironpipe_session=evil")
        .header(HeaderName::from_static("x-keep"), "yes")
        .json(serde_json::json!({}))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text);
    let item = trigger_item(&app, run_id(&response)).await;
    let headers = item["headers"].as_object().expect("headers");
    assert!(!headers.contains_key("x-api-key"));
    assert!(!headers.contains_key("authorization"));
    assert!(!headers.contains_key("cookie"));
    assert_eq!(headers.get("x-keep").and_then(Value::as_str), Some("yes"));
    assert!(!item.to_string().contains("token-123"));
}

#[tokio::test]
async fn hmac_authentication_verifies_the_raw_body() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let credential_id = create_credential(
        &app,
        &cookie,
        "HMAC",
        "header",
        serde_json::json!({ "name": "X-Signature", "value": "hmac-secret" }),
    )
    .await;
    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow(
            "HMAC",
            "auth-hmac",
            serde_json::json!({
                "authentication": "hmac",
                "hmac_credential": credential_id,
            }),
        ),
    )
    .await;

    let body = r#"{"event":"paid"}"#;
    let signature = hmac_signature("hmac-secret", body.as_bytes());

    let missing = app
        .call(Method::POST, "/hook/auth-hmac")
        .raw_body(body, "application/json")
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::UNAUTHORIZED);
    assert_eq!(missing.error_code(), "unauthorized");

    let changed = app
        .call(Method::POST, "/hook/auth-hmac")
        .header(HeaderName::from_static("x-signature"), &signature)
        .raw_body(r#"{"event":"stolen"}"#, "application/json")
        .send()
        .await;
    assert_eq!(changed.status, StatusCode::UNAUTHORIZED);
    assert_eq!(changed.error_code(), "unauthorized");

    // Whitespace changes also change the signed raw bytes.
    let respaced = app
        .call(Method::POST, "/hook/auth-hmac")
        .header(HeaderName::from_static("x-signature"), &signature)
        .raw_body(r#"{"event": "paid"}"#, "application/json")
        .send()
        .await;
    assert_eq!(respaced.status, StatusCode::UNAUTHORIZED);

    let garbage = app
        .call(Method::POST, "/hook/auth-hmac")
        .header(HeaderName::from_static("x-signature"), "deadbeef")
        .raw_body(body, "application/json")
        .send()
        .await;
    assert_eq!(garbage.status, StatusCode::UNAUTHORIZED);

    let response = app
        .call(Method::POST, "/hook/auth-hmac")
        .header(HeaderName::from_static("x-signature"), &signature)
        .header(HeaderName::from_static("authorization"), "Bearer other")
        .header(HeaderName::from_static("cookie"), "ironpipe_session=evil")
        .raw_body(body, "application/json")
        .send()
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text);
    let item = trigger_item(&app, run_id(&response)).await;
    let headers = item["headers"].as_object().expect("headers");
    assert!(!headers.contains_key("x-signature"));
    assert!(!headers.contains_key("authorization"));
    assert!(!headers.contains_key("cookie"));
    assert_eq!(item["body"], serde_json::json!({ "event": "paid" }));

    let prefixed = app
        .call(Method::POST, "/hook/auth-hmac")
        .header(
            HeaderName::from_static("x-signature"),
            &format!("sha256={signature}"),
        )
        .raw_body(body, "application/json")
        .send()
        .await;
    assert_eq!(prefixed.status, StatusCode::ACCEPTED, "{}", prefixed.text);
}

#[tokio::test]
async fn none_authentication_accepts_requests_without_credentials() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow(
            "None",
            "auth-none",
            serde_json::json!({ "authentication": "none" }),
        ),
    )
    .await;
    let response = app
        .call(Method::POST, "/hook/auth-none")
        .json(serde_json::json!({}))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text);
}
