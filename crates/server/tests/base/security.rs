use axum::http::{Method, StatusCode, header::ACCEPT_ENCODING};
use ironpipe_server::ConfigOverrides;
use serde_json::{Value, json};

use crate::support::{TestApp, TestResponse};

fn api_routes() -> Vec<(&'static str, String)> {
    let id = "00000000-0000-7000-8000-000000000000";
    vec![
        ("POST", "/api/logout".to_owned()),
        ("GET", "/api/me".to_owned()),
        ("POST", "/api/password".to_owned()),
        ("GET", "/api/sessions".to_owned()),
        ("DELETE", format!("/api/sessions/{id}")),
        ("GET", "/api/tokens".to_owned()),
        ("POST", "/api/tokens".to_owned()),
        ("DELETE", format!("/api/tokens/{id}")),
        ("GET", "/api/node-types".to_owned()),
        ("GET", "/api/workflows".to_owned()),
        ("POST", "/api/workflows".to_owned()),
        ("GET", format!("/api/workflows/{id}")),
        ("PUT", format!("/api/workflows/{id}")),
        ("DELETE", format!("/api/workflows/{id}")),
        ("POST", format!("/api/workflows/{id}/duplicate")),
        ("POST", "/api/workflows/import".to_owned()),
        ("GET", format!("/api/workflows/{id}/export")),
        ("POST", "/api/workflows/validate".to_owned()),
        ("POST", format!("/api/workflows/{id}/publish")),
        ("POST", format!("/api/workflows/{id}/unpublish")),
        ("GET", format!("/api/workflows/{id}/versions")),
        ("POST", format!("/api/workflows/{id}/versions/{id}/restore")),
        ("POST", format!("/api/workflows/{id}/run")),
        ("POST", format!("/api/workflows/{id}/listen")),
        ("DELETE", format!("/api/workflows/{id}/listen")),
        ("GET", "/api/runs".to_owned()),
        ("GET", format!("/api/runs/{id}")),
        ("DELETE", format!("/api/runs/{id}")),
        ("GET", format!("/api/runs/{id}/steps/node_a/data")),
        ("POST", format!("/api/runs/{id}/cancel")),
        ("POST", format!("/api/runs/{id}/retry")),
        ("GET", format!("/api/runs/{id}/events")),
        ("GET", "/api/credential-types".to_owned()),
        ("GET", "/api/credentials".to_owned()),
        ("POST", "/api/credentials".to_owned()),
        ("GET", format!("/api/credentials/{id}")),
        ("PUT", format!("/api/credentials/{id}")),
        ("DELETE", format!("/api/credentials/{id}")),
        ("POST", format!("/api/credentials/{id}/test")),
        ("GET", format!("/api/credentials/{id}/models")),
        ("GET", "/api/variables".to_owned()),
        ("PUT", "/api/variables".to_owned()),
        ("GET", "/api/settings".to_owned()),
        ("PUT", "/api/settings".to_owned()),
        ("POST", "/api/expressions/preview".to_owned()),
        ("POST", "/api/schedules/preview".to_owned()),
        ("POST", "/api/import/curl".to_owned()),
    ]
}

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}

#[tokio::test]
async fn every_api_route_is_private_unless_public() {
    let app = TestApp::new().await;
    for (name, path) in api_routes() {
        let response = app.call(method(name), &path).send().await;
        assert_eq!(
            response.status,
            StatusCode::UNAUTHORIZED,
            "{name} {path} leaked: {}",
            response.text
        );
        assert_eq!(response.error_code(), "unauthenticated", "{name} {path}");
    }

    // The three public methods.
    let setup_state = app.get("/api/setup").await;
    assert_eq!(setup_state.status, StatusCode::OK);
    let login = app
        .call(Method::POST, "/api/login")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(login.status, StatusCode::CONFLICT);
    assert_eq!(login.error_code(), "setup_required");
    let setup = app
        .call(Method::POST, "/api/setup")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(setup.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn unknown_api_paths_need_auth_then_return_the_error_shape() {
    let app = TestApp::new().await;
    let anonymous = app.get("/api/unknown").await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let cookie = app.setup().await;
    let authenticated = app
        .call(Method::GET, "/api/unknown")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(authenticated.status, StatusCode::NOT_FOUND);
    assert_eq!(authenticated.error_code(), "not_found");
    assert_eq!(authenticated.json["error"]["run_id"], json!(null));
    assert!(authenticated.json["error"]["issues"].is_array());
}

#[tokio::test]
async fn public_paths_stay_public() {
    let app = TestApp::new().await;

    let health = app.get("/healthz").await;
    assert_eq!(health.status, StatusCode::OK);
    assert_eq!(health.json["status"], json!("ok"));
    assert_eq!(health.json["version"], json!(env!("CARGO_PKG_VERSION")));

    for path in ["/hook/demo", "/form/demo", "/chat/demo", "/resume/token"] {
        let response = app.get(path).await;
        assert_ne!(response.status, StatusCode::UNAUTHORIZED, "{path}");
    }

    let method = app.call(Method::POST, "/healthz").send().await;
    assert_eq!(method.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(method.error_code(), "method_not_allowed");
}

#[tokio::test]
async fn cookie_requests_changing_data_need_a_matching_origin() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let missing = app
        .call(Method::POST, "/api/logout")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::FORBIDDEN);
    assert_eq!(missing.error_code(), "origin_mismatch");

    let evil = app
        .call(Method::POST, "/api/logout")
        .cookie(&cookie)
        .origin("http://evil.example")
        .send()
        .await;
    assert_eq!(evil.status, StatusCode::FORBIDDEN);
    assert_eq!(evil.error_code(), "origin_mismatch");

    for origin in [
        "https://localhost:7878",
        "http://localhost:7879",
        "null",
        "http://localhost:7878/path",
    ] {
        let response = app
            .call(Method::POST, "/api/tokens")
            .cookie(&cookie)
            .origin(origin)
            .json(json!({ "name": "x" }))
            .send()
            .await;
        assert_eq!(response.status, StatusCode::FORBIDDEN, "{origin}");
        assert_eq!(response.error_code(), "origin_mismatch", "{origin}");
    }

    // Safe methods do not need an Origin.
    let read = app
        .call(Method::GET, "/api/me")
        .cookie(&cookie)
        .origin("http://evil.example")
        .send()
        .await;
    assert_eq!(read.status, StatusCode::OK);

    // A matching Origin works.
    let ok = app
        .call(Method::POST, "/api/tokens")
        .session(&cookie)
        .json(json!({ "name": "allowed" }))
        .send()
        .await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.text);
}

fn manual_draft() -> Value {
    json!({ "draft": {
        "format": 1,
        "name": "Origin check",
        "settings": {
            "timezone": "UTC",
            "timeout_ms": 300_000,
            "error_workflow": null,
            "save_runs": "all",
        },
        "nodes": [{
            "id": "start",
            "type": "trigger.manual",
            "type_version": 1,
            "name": "Start",
            "position": { "x": 0.0, "y": 0.0 },
            "params": {},
        }],
        "edges": [],
    }})
}

async fn create_workflow(app: &TestApp, cookie: &str, origin: Option<&str>) -> TestResponse {
    let mut call = app.call(Method::POST, "/api/workflows").cookie(cookie);
    if let Some(origin) = origin {
        call = call.origin(origin);
    }
    call.json(manual_draft()).send().await
}

fn assert_origin_rejected(response: &TestResponse, origin: Option<&str>) {
    assert_eq!(response.status, StatusCode::FORBIDDEN, "{origin:?}");
    assert_eq!(response.error_code(), "origin_mismatch", "{origin:?}");
}

#[tokio::test]
async fn vite_origin_is_rejected_under_the_default_public_url() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let origin = Some("http://localhost:5173");
    let rejected = create_workflow(&app, &cookie, origin).await;
    assert_origin_rejected(&rejected, origin);
    let message = rejected.json["error"]["message"].as_str().unwrap();
    assert!(message.contains("http://localhost:7878"), "{message}");
    let list = app
        .call(Method::GET, "/api/workflows")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.text);
    assert!(!list.text.contains("Origin check"), "{}", list.text);

    for origin in [
        "http://localhost:7878",
        "http://127.0.0.1:7878",
        "http://[::1]:7878",
    ] {
        let response = create_workflow(&app, &cookie, Some(origin)).await;
        assert_eq!(response.status, StatusCode::CREATED, "{origin}");
    }
}

#[tokio::test]
async fn vite_origin_can_create_workflows_when_it_is_the_public_url() {
    let app = TestApp::with_overrides(ConfigOverrides {
        public_url: Some("http://localhost:5173".to_owned()),
        ..ConfigOverrides::default()
    })
    .await;
    let cookie = app.setup().await;

    for origin in ["http://localhost:5173", "http://127.0.0.1:5173"] {
        let response = create_workflow(&app, &cookie, Some(origin)).await;
        assert_eq!(response.status, StatusCode::CREATED, "{origin}");
    }

    for origin in [
        Some("http://localhost:7878"),
        Some("http://localhost:5174"),
        Some("https://localhost:5173"),
        Some("http://evil.example"),
        None,
    ] {
        let response = create_workflow(&app, &cookie, origin).await;
        assert_origin_rejected(&response, origin);
    }
}

#[tokio::test]
async fn api_tokens_skip_the_origin_check() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let created = app
        .call(Method::POST, "/api/tokens")
        .session(&cookie)
        .json(json!({ "name": "script" }))
        .send()
        .await;
    let token = created.json["value"].as_str().unwrap();

    let response = app
        .call(Method::POST, "/api/tokens")
        .bearer(token)
        .origin("http://evil.example")
        .raw_body(
            serde_json::to_vec(&json!({ "name": "second" })).unwrap(),
            "application/json",
        )
        .send()
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text);
}

#[tokio::test]
async fn oversized_bodies_are_rejected_in_the_shared_format() {
    let app = TestApp::with_overrides(ConfigOverrides {
        max_body_bytes: Some(1024),
        ..ConfigOverrides::default()
    })
    .await;
    let body = json!({ "password": "x".repeat(5000) });
    let response = app.call(Method::POST, "/api/login").json(body).send().await;
    assert_eq!(response.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(response.error_code(), "body_too_large");
    assert!(response.json["error"]["message"].is_string());
}

#[tokio::test]
async fn malformed_bodies_use_the_shared_format() {
    let app = TestApp::new().await;
    for request in [
        app.call(Method::POST, "/api/login")
            .raw_body("{bad", "application/json"),
        app.call(Method::POST, "/api/login")
            .raw_body("{}", "text/plain"),
        app.call(Method::POST, "/api/login")
            .json(json!("not an object")),
    ] {
        let response = request.send().await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST);
        assert_eq!(response.error_code(), "malformed_request");
        assert_eq!(response.json["error"]["run_id"], json!(null));
    }
}

#[tokio::test]
async fn node_types_lists_the_registered_descriptors() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let response = app
        .call(Method::GET, "/api/node-types")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    let list = response.json.as_array().unwrap();
    assert!(!list.is_empty());
    let types: Vec<&str> = list
        .iter()
        .filter_map(|node| node["type"].as_str())
        .collect();
    assert!(types.contains(&"logic.if"));
    assert!(types.contains(&"action.http"));
    assert!(types.contains(&"trigger.manual"));
    let first = &list[0];
    for field in [
        "type",
        "version",
        "name",
        "description",
        "group",
        "icon",
        "inputs",
        "params",
        "safe_to_repeat",
    ] {
        assert!(first.get(field).is_some(), "descriptor missing {field}");
    }
}

#[tokio::test]
async fn security_headers_and_request_ids_are_present_everywhere() {
    let app = TestApp::new().await;

    let health = app.get("/healthz").await;
    assert_eq!(health.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(health.header("x-frame-options"), Some("DENY"));
    assert_eq!(health.header("referrer-policy"), Some("no-referrer"));
    assert!(health.header("permissions-policy").is_some());
    let csp = health.header("content-security-policy").unwrap();
    assert!(csp.contains("default-src 'self'"), "{csp}");
    assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
    assert!(health.header("strict-transport-security").is_none());
    let request_id = health.header("x-request-id").expect("request id");
    assert!(!request_id.is_empty());

    // Errors carry the headers too, because the middleware wraps authentication.
    let unauthorized = app.get("/api/me").await;
    assert_eq!(unauthorized.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauthorized.header("x-content-type-options"),
        Some("nosniff")
    );
    assert!(unauthorized.header("content-security-policy").is_some());
    assert!(unauthorized.header("x-request-id").is_some());
    assert_eq!(unauthorized.json["error"]["code"], json!("unauthenticated"));
    assert_eq!(unauthorized.json["error"]["run_id"], json!(null));
    assert!(unauthorized.json["error"]["issues"].is_array());

    let supplied = app
        .call(Method::GET, "/healthz")
        .header(
            axum::http::HeaderName::from_static("x-request-id"),
            "test-request-id-123",
        )
        .send()
        .await;
    assert_eq!(supplied.header("x-request-id"), Some("test-request-id-123"));
}

#[tokio::test]
async fn https_public_url_adds_hsts() {
    let app = TestApp::with_overrides(ConfigOverrides {
        public_url: Some("https://ironpipe.example.com".to_owned()),
        ..ConfigOverrides::default()
    })
    .await;
    let health = app.get("/healthz").await;
    let hsts = health.header("strict-transport-security").unwrap();
    assert!(hsts.contains("max-age="), "{hsts}");
}

#[tokio::test]
async fn responses_are_compressed_when_accepted() {
    let app = TestApp::new().await;
    let response = app
        .call(Method::GET, "/api/me")
        .header(ACCEPT_ENCODING, "gzip")
        .send()
        .await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    let encoding = response.header("content-encoding").unwrap_or("");
    assert!(
        encoding == "gzip" || encoding == "br",
        "expected compressed error response, got {encoding:?}"
    );
}
