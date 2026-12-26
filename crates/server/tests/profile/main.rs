//! Integration tests for reading and updating the owner profile.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[allow(dead_code)] // The shared server harness has helpers these tests do not need.
#[path = "../base/support.rs"]
mod support;

use axum::http::{Method, StatusCode};
use ironpipe_core::store::AuthStore as _;
use ironpipe_server::ConfigOverrides;
use ironpipe_store::SqliteStore;
use serde_json::{Value, json};

use support::{TEST_KEY, TestApp};

fn profile() -> Value {
    json!({ "full_name": "  Grace Hopper ", "email": " grace@example.com " })
}

async fn me(app: &TestApp, cookie: &str) -> Value {
    app.call(Method::GET, "/api/me")
        .cookie(cookie)
        .send()
        .await
        .json
}

#[tokio::test]
async fn the_owner_updates_the_profile_and_nothing_else() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let mut body = profile();
    body["timezone"] = json!("America/Santo_Domingo");
    body["password"] = json!("a different password");
    let updated = app
        .call(Method::PUT, "/api/me")
        .session(&cookie)
        .json(body)
        .send()
        .await;

    assert_eq!(updated.status, StatusCode::OK, "{}", updated.text);
    let expected = json!({
        "full_name": "Grace Hopper",
        "email": "grace@example.com",
        "timezone": "UTC",
    });
    assert_eq!(updated.json, expected);
    assert_eq!(me(&app, &cookie).await, expected);
    // The old password still signs in, and sign-in returns the profile.
    let login = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": "correct horse battery" }))
        .send()
        .await;
    assert_eq!(login.json, expected);
}

#[tokio::test]
async fn updates_need_authentication_and_a_matching_origin_for_cookies() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let anonymous = app
        .call(Method::PUT, "/api/me")
        .json(profile())
        .send()
        .await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    let no_origin = app
        .call(Method::PUT, "/api/me")
        .cookie(&cookie)
        .json(profile())
        .send()
        .await;
    assert_eq!(no_origin.error_code(), "origin_mismatch");
    let foreign = app
        .call(Method::PUT, "/api/me")
        .cookie(&cookie)
        .origin("http://evil.example")
        .json(profile())
        .send()
        .await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    assert_eq!(me(&app, &cookie).await["full_name"], json!("Ada Lovelace"));

    let token = app
        .call(Method::POST, "/api/tokens")
        .session(&cookie)
        .json(json!({ "name": "script" }))
        .send()
        .await;
    let by_token = app
        .call(Method::PUT, "/api/me")
        .bearer(token.json["value"].as_str().unwrap())
        .json(profile())
        .send()
        .await;
    assert_eq!(by_token.status, StatusCode::OK, "{}", by_token.text);
}

#[tokio::test]
async fn invalid_updates_are_rejected_and_change_nothing() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    for body in [
        json!({}),
        json!({ "full_name": " ", "email": "grace@localhost" }),
    ] {
        let response = app
            .call(Method::PUT, "/api/me")
            .session(&cookie)
            .json(body)
            .send()
            .await;
        assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
        let issues = &response.json["error"]["issues"];
        assert_eq!(issues[0]["path"], json!("full_name"));
        assert_eq!(issues[1]["path"], json!("email"));
    }
    assert_eq!(me(&app, &cookie).await["email"], json!("ada@example.com"));
}

#[tokio::test]
async fn a_migrated_owner_signs_in_and_the_update_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        let overrides = ConfigOverrides {
            data_dir: Some(dir.path().to_path_buf()),
            ..ConfigOverrides::default()
        };
        TestApp::sqlite(overrides, Some(TEST_KEY))
    };
    open().await.unwrap().setup().await;
    // What the migration leaves behind for an existing owner.
    let store = SqliteStore::open(dir.path().join("ironpipe.db"))
        .await
        .unwrap();
    store
        .set_profile(String::new(), String::new())
        .await
        .unwrap();
    store.close().await;

    let app = open().await.unwrap();
    let cookie = app.login("correct horse battery").await;
    assert_eq!(me(&app, &cookie).await["full_name"], json!(""));
    let updated = app
        .call(Method::PUT, "/api/me")
        .session(&cookie)
        .json(profile())
        .send()
        .await;
    assert_eq!(updated.status, StatusCode::OK, "{}", updated.text);
    drop(app);

    let reopened = open().await.unwrap();
    let after = me(&reopened, &cookie).await;
    assert_eq!(after["full_name"], json!("Grace Hopper"));
    assert_eq!(after["email"], json!("grace@example.com"));
}
