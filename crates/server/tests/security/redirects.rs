//! Redirect handling tests: HTTP step hops, form endings, and Respond redirects.

use std::sync::Arc;

use axum::{
    Router,
    http::{StatusCode, header::LOCATION},
    response::IntoResponse,
    routing::get,
};
use serde_json::{Value, json};

use crate::support::{LocalServer, TestApp, capturing_server, edge, http_params, node, workflow};

fn redirect_router(target: String) -> Router {
    let target_clone = target.clone();
    Router::new()
        .route(
            "/start",
            get(move || {
                let target = target_clone.clone();
                async move { (StatusCode::TEMPORARY_REDIRECT, [(LOCATION, target)]).into_response() }
            }),
        )
        .route(
            "/script",
            get(|| async {
                (
                    StatusCode::FOUND,
                    [(LOCATION, "javascript:alert(1)")],
                )
                    .into_response()
            }),
        )
        .route(
            "/file",
            get(|| async {
                (StatusCode::FOUND, [(LOCATION, "file:///etc/passwd")]).into_response()
            }),
        )
        .route(
            "/userinfo",
            get(|| async {
                (
                    StatusCode::FOUND,
                    [(LOCATION, "http://user:pass@127.0.0.1:1/landing")],
                )
                    .into_response()
            }),
        )
        .route(
            "/loop",
            get(|| async { (StatusCode::FOUND, [(LOCATION, "/loop")]).into_response() }),
        )
}

async fn http_run(app: &TestApp, cookie: &str, url: &str, extra: Value) -> Value {
    let credential = app
        .create_credential(
            cookie,
            "Redirect bearer",
            "bearer",
            json!({ "token": "redirect_sentinel_token_1234" }),
        )
        .await;
    let params = http_params(
        url,
        json!({
            "auth_type": "bearer",
            "auth_bearer": credential,
            "timeout_ms": 3000,
        }),
    );
    let mut params = params;
    if let (Some(base), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    let draft = workflow(
        "HTTP redirect",
        vec![
            node("start", "trigger.manual", json!({})),
            node("fetch", "action.http", params),
        ],
        vec![edge("start", "fetch")],
    );
    let id = app.create_workflow(cookie, draft).await;
    let run = app.run_draft(cookie, &id, json!({})).await;
    app.wait_terminal(cookie, run).await
}

#[tokio::test]
async fn http_redirects_drop_credentials_across_origins_and_refuse_other_schemes() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let (landing, captured) = capturing_server().await;
    let target = format!("{}/landing", landing.url);
    let server = LocalServer::start(
        redirect_router(target),
        Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    )
    .await;

    // A 307 redirect to another origin keeps the request but drops credentials.
    let detail = http_run(&app, &cookie, &format!("{}/start", server.url), json!({})).await;
    assert_eq!(detail["status"], json!("success"), "{detail}");
    assert_eq!(landing.hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    let received = captured.lock().unwrap().clone();
    assert_eq!(received.len(), 1);
    assert!(
        received[0].is_none(),
        "credentials leaked across origins: {received:?}"
    );
    assert!(
        !detail.to_string().contains("redirect_sentinel_token_1234"),
        "the run leaked the credential: {detail}"
    );

    // Redirects to non-HTTP schemes and URLs with userinfo are refused.
    for path in ["/script", "/file", "/userinfo"] {
        let detail = http_run(&app, &cookie, &format!("{}{path}", server.url), json!({})).await;
        assert_eq!(detail["status"], json!("failed"), "{path}: {detail}");
        let text = detail.to_string();
        assert!(
            text.contains("invalid_redirect")
                || text.contains("different kind of address")
                || text.contains("username or password"),
            "{path}: {text}"
        );
    }

    // Redirect loops stop at the step's maximum.
    let detail = http_run(
        &app,
        &cookie,
        &format!("{}/loop", server.url),
        json!({ "max_redirects": 2 }),
    )
    .await;
    assert_eq!(detail["status"], json!("failed"), "{detail}");
    let text = detail.to_string();
    assert!(
        text.contains("too_many_redirects") || text.contains("redirected more than 2 times"),
        "{text}"
    );
}

#[tokio::test]
async fn form_ending_url_rejects_unsafe_redirect_targets() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;

    // Schemes and control characters are refused at publish validation.
    for (path, bad) in [
        ("bad-js", "javascript:alert(1)"),
        ("bad-data", "data:text/html,<script>alert(1)</script>"),
    ] {
        let id = app
            .create_workflow(
                &cookie,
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
                            "ending": "redirect",
                            "ending_message": "Thanks",
                            "ending_url": bad,
                            "submit_label": "Send",
                        }),
                    )],
                    vec![],
                ),
            )
            .await;
        let published = app.publish(&cookie, &id).await;
        assert_eq!(
            published.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad:?} was accepted for publish: {}",
            published.text
        );
        assert!(
            published.text.contains("ending_url"),
            "{bad:?}: {}",
            published.text
        );
    }

    // Values that pass the simple prefix check still fall back to the safe
    // confirmation page at runtime instead of becoming an open redirect.
    for (path, bad) in [
        ("bad-proto", "//evil.example/steal"),
        ("bad-backslash", "/\\evil.example/steal"),
        ("bad-control", "https://example.com/\r\nX-Injected: 1"),
    ] {
        let action = format!("/form/{path}");
        let id = app
            .create_workflow(
                &cookie,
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
                            "ending": "redirect",
                            "ending_message": "Thanks",
                            "ending_url": bad,
                            "submit_label": "Send",
                        }),
                    )],
                    vec![],
                ),
            )
            .await;
        let published = app.publish(&cookie, &id).await;
        assert_eq!(published.status, StatusCode::OK, "{}", published.text);
        let response = app
            .call(axum::http::Method::POST, &action)
            .form(&[("name", "Ana")])
            .send()
            .await;
        let location = response.header("location").unwrap_or("");
        assert!(
            location.starts_with(&format!("/form/{path}?done=")),
            "{bad:?} produced unsafe Location {location:?}"
        );
        assert!(!location.contains("evil.example"), "{location}");
        assert!(
            !location.contains('\r') && !location.contains('\n'),
            "{location}"
        );
        assert!(response.headers.get("x-injected").is_none());
    }

    // A safe same-origin path and an https address still redirect.
    for (path, good) in [
        ("safe-path", "/thank-you"),
        ("safe-https", "https://example.com/thanks"),
    ] {
        let action = format!("/form/{path}");
        let id = app
            .create_workflow(
                &cookie,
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
                            "ending": "redirect",
                            "ending_message": "Thanks",
                            "ending_url": good,
                            "submit_label": "Send",
                        }),
                    )],
                    vec![],
                ),
            )
            .await;
        let published = app.publish(&cookie, &id).await;
        assert_eq!(published.status, StatusCode::OK, "{}", published.text);
        let response = app
            .call(axum::http::Method::POST, &action)
            .form(&[("name", "Ana")])
            .send()
            .await;
        assert_eq!(response.status, StatusCode::SEE_OTHER, "{}", response.text);
        assert_eq!(response.header("location"), Some(good), "{good}");
    }
}

#[tokio::test]
async fn respond_redirects_validate_targets_and_keep_location_authoritative() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;

    let respond_draft = |path: &str, redirect_url: &str, headers: Value| {
        workflow(
            "Redirect",
            vec![
                node(
                    "hook",
                    "trigger.webhook",
                    json!({
                        "path": path,
                        "method": "POST",
                        "authentication": "none",
                        "response_mode": "respond_step",
                    }),
                ),
                node(
                    "respond",
                    "action.respond",
                    json!({
                        "status": 200,
                        "headers": headers,
                        "body_type": "redirect",
                        "redirect_url": redirect_url,
                    }),
                ),
            ],
            vec![edge("hook", "respond")],
        )
    };

    for bad in [
        "javascript:alert(1)",
        "//evil.example/x",
        "/\\evil.example",
        "file:///etc/passwd",
        "data:text/html,x",
    ] {
        let draft = respond_draft("bad-redirect", bad, json!([]));
        let id = app.create_workflow(&cookie, draft).await;
        let published = app.publish(&cookie, &id).await;
        assert_eq!(
            published.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad:?} was accepted: {}",
            published.text
        );
    }

    let draft = respond_draft(
        "good-redirect",
        "/local/next",
        json!([{ "name": "location", "value": "https://evil.example" }]),
    );
    let id = app.create_workflow(&cookie, draft).await;
    let published = app.publish(&cookie, &id).await;
    assert_eq!(published.status, StatusCode::OK, "{}", published.text);
    let response = app
        .call(axum::http::Method::POST, "/hook/good-redirect")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::FOUND, "{}", response.text);
    assert_eq!(response.header("location"), Some("/local/next"));
}
