//! Path traversal tests for embedded assets, API identifiers, and public trigger
//! paths.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::support::{TestApp, node, webhook_params, workflow};

fn form_trigger(path: &str) -> Value {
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
                    "required": false,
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

fn chat_trigger(path: &str) -> Value {
    workflow(
        "Chat",
        vec![node(
            "chat",
            "trigger.chat",
            json!({
                "path": path,
                "welcome_message": "",
                "access": "public",
                "password_credential": "",
                "allowed_origins": "",
            }),
        )],
        vec![],
    )
}

fn webhook_trigger(path: &str) -> Value {
    workflow(
        "Webhook",
        vec![node(
            "hook",
            "trigger.webhook",
            webhook_params(path, json!({})),
        )],
        vec![],
    )
}

#[tokio::test]
async fn asset_route_never_serves_files_outside_the_embedded_bundle() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    for path in [
        "/assets/../../Cargo.toml",
        "/../../Cargo.toml",
        "/..%2f..%2fCargo.toml",
        "/%2e%2e/%2e%2e/Cargo.toml",
        "/assets/..%5c..%5cCargo.toml",
        "/Cargo.toml",
        "/../etc/passwd",
        "/..%2f..%2fetc%2fpasswd",
        "/assets/../../crates/server/src/secrets.rs",
    ] {
        let response = app.get(path).await;
        assert!(
            !response.text.contains("[workspace]"),
            "{path} leaked Cargo.toml: {}",
            response.text
        );
        assert!(
            !response.text.contains("root:x:0:0"),
            "{path} leaked passwd: {}",
            response.text
        );
        assert!(
            !response.text.contains("SecretService"),
            "{path} leaked source: {}",
            response.text
        );
        assert_ne!(
            response.status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{path}: {}",
            response.text
        );
    }

    // API paths hidden behind dot segments never bypass authentication.
    for path in ["/api/../api/me", "/api/%2e%2e/api/me", "/api/./me"] {
        let anonymous = app.get(path).await;
        assert_ne!(anonymous.status, StatusCode::OK, "{path}");
        assert_ne!(
            anonymous.status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{path}"
        );
        let with_cookie = app.call(Method::GET, path).cookie(&cookie).send().await;
        assert_ne!(with_cookie.status, StatusCode::INTERNAL_SERVER_ERROR);
    }
}

#[tokio::test]
async fn trigger_paths_reject_traversal_and_odd_characters() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let invalid = [
        "../secret",
        "a/../b",
        "/leading",
        "trailing/",
        "a//b",
        "a/./b",
        "bad space",
        "bad?query",
        "bad#fragment",
        "bad\\slash",
        "%2e%2e/encoded",
        "bad<tag>",
        "bad\"quote",
    ];

    for path in invalid {
        for draft in [
            form_trigger(path),
            chat_trigger(path),
            webhook_trigger(path),
        ] {
            let id = app.create_workflow(&cookie, draft).await;
            let published = app.publish(&cookie, &id).await;
            assert_eq!(
                published.status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "path {path:?} was accepted by publish: {}",
                published.text
            );
            assert_eq!(published.error_code(), "validation_failed");
            assert!(
                published.text.contains("path"),
                "missing path issue for {path:?}: {}",
                published.text
            );
        }
    }

    // Valid nested paths are still allowed.
    for (draft, expected) in [
        (
            form_trigger("group/form-1.0_x~y"),
            "/form/group/form-1.0_x~y",
        ),
        (chat_trigger("group/chat-1"), "/chat/group/chat-1"),
        (webhook_trigger("group/hook-1"), "/hook/group/hook-1"),
    ] {
        let id = app.create_workflow(&cookie, draft).await;
        let published = app.publish(&cookie, &id).await;
        assert_eq!(published.status, StatusCode::OK, "{}", published.text);
        let page = app.get(expected).await;
        assert_ne!(page.status, StatusCode::NOT_FOUND, "{expected}");
    }
}

#[tokio::test]
async fn listen_and_public_routes_never_resolve_traversal_paths() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;

    // A draft with an invalid trigger path can exist but cannot be listened to.
    let draft = webhook_trigger("../escape");
    let id = app.create_workflow(&cookie, draft).await;
    let listen = app
        .call(Method::POST, &format!("/api/workflows/{id}/listen"))
        .session(&cookie)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(
        listen.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        listen.text
    );
    assert_eq!(listen.error_code(), "validation_failed");

    for path in [
        "/form/../secret",
        "/form/..%2f..%2fCargo.toml",
        "/chat/../secret",
        "/chat/..%2f..%2fCargo.toml",
        "/hook/../secret",
        "/hook/..%2f..%2fCargo.toml",
    ] {
        let response = app.call(Method::POST, path).json(json!({})).send().await;
        assert_eq!(
            response.status,
            StatusCode::NOT_FOUND,
            "{path}: {}",
            response.text
        );
    }
}

#[tokio::test]
async fn malformed_identifiers_are_not_found_not_server_errors() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    for path in [
        "/api/workflows/not-a-uuid",
        "/api/workflows/..%2f..%2fetc%2fpasswd",
        "/api/runs/not-a-uuid",
        "/api/runs/..%2f..%2fetc%2fpasswd",
        "/api/credentials/not-a-uuid",
        "/api/credentials/..%2f..%2fetc%2fpasswd",
    ] {
        let response = app.call(Method::GET, path).cookie(&cookie).send().await;
        assert_eq!(
            response.status,
            StatusCode::NOT_FOUND,
            "{path}: {}",
            response.text
        );
        assert_eq!(response.error_code(), "not_found", "{path}");
    }

    // Delete methods with malformed IDs also fail safely.
    for path in [
        "/api/sessions/not-a-uuid",
        "/api/tokens/not-a-uuid",
        "/api/sessions/garbage",
        "/api/tokens/garbage",
    ] {
        let response = app.call(Method::DELETE, path).session(&cookie).send().await;
        assert_eq!(
            response.status,
            StatusCode::NOT_FOUND,
            "{path}: {}",
            response.text
        );
        assert_eq!(response.error_code(), "not_found", "{path}");
    }
}
