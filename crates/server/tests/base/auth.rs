use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde_json::json;

use crate::support::TestApp;

const PASSWORD: &str = "correct horse battery";

#[tokio::test]
async fn login_rejects_wrong_password_and_unknown_fields() {
    let app = TestApp::new().await;
    app.setup().await;

    let wrong = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": "not the password" }))
        .send()
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.error_code(), "wrong_password");
    assert!(wrong.set_cookie_cookie().is_none());

    let missing = app
        .call(Method::POST, "/api/login")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(missing.error_code(), "validation_failed");
    assert_eq!(
        missing.json["error"]["issues"][0]["path"],
        json!("password")
    );
}

#[tokio::test]
async fn login_before_setup_is_a_conflict() {
    let app = TestApp::new().await;
    let response = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": PASSWORD }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::CONFLICT);
    assert_eq!(response.error_code(), "setup_required");
}

#[tokio::test]
async fn login_sets_a_session_cookie_and_me_returns_the_timezone() {
    let app = TestApp::new().await;
    app.setup().await;

    let response = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": PASSWORD }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    assert_eq!(response.json["timezone"], json!("UTC"));
    let cookie_header = response.raw_set_cookies().join("; ");
    assert!(cookie_header.contains("HttpOnly"));
    assert!(cookie_header.contains("SameSite=Lax"));
    assert!(cookie_header.contains("Max-Age="));

    let cookie = response.set_cookie_cookie().unwrap();
    let me = app
        .call(Method::GET, "/api/me")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json["timezone"], json!("UTC"));

    let tampered = app
        .call(Method::GET, "/api/me")
        .cookie("not-a-real-token")
        .send()
        .await;
    assert_eq!(tampered.status, StatusCode::UNAUTHORIZED);
    assert_eq!(tampered.error_code(), "unauthenticated");
}

#[tokio::test]
async fn login_failures_are_rate_limited_and_reset_after_the_window() {
    let app = TestApp::new().await;
    app.setup().await;

    for _ in 0..5 {
        let wrong = app
            .call(Method::POST, "/api/login")
            .json(json!({ "password": "wrong password" }))
            .send()
            .await;
        assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
        assert_eq!(wrong.error_code(), "wrong_password");
    }
    let blocked = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": PASSWORD }))
        .send()
        .await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(blocked.error_code(), "rate_limited");
    let retry_after: u64 = blocked.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=60).contains(&retry_after));

    // Another client is unaffected by this limit.
    let other = app
        .app()
        .clone()
        .layer(axum::extract::connect_info::MockConnectInfo(
            std::net::SocketAddr::from(([127, 0, 0, 2], 40000)),
        ));
    let request = axum::http::Request::builder()
        .method(Method::POST)
        .uri("/api/login")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            serde_json::to_vec(&json!({ "password": PASSWORD })).unwrap(),
        ))
        .unwrap();
    use tower::ServiceExt as _;
    let response = other.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    app.clock.advance(Duration::from_secs(60));
    let ok = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": PASSWORD }))
        .send()
        .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text);
}

#[tokio::test]
async fn a_successful_login_clears_previous_failures() {
    let app = TestApp::new().await;
    app.setup().await;

    for _ in 0..4 {
        let _ = app
            .call(Method::POST, "/api/login")
            .json(json!({ "password": "wrong password" }))
            .send()
            .await;
    }
    let ok = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": PASSWORD }))
        .send()
        .await;
    assert_eq!(ok.status, StatusCode::OK);

    for _ in 0..4 {
        let wrong = app
            .call(Method::POST, "/api/login")
            .json(json!({ "password": "wrong password" }))
            .send()
            .await;
        assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn expired_sessions_are_rejected_and_removed() {
    let app = TestApp::new().await;
    app.setup().await;
    let first = app.login(PASSWORD).await;

    app.clock.advance(Duration::from_secs(31 * 24 * 60 * 60));
    let expired = app.call(Method::GET, "/api/me").cookie(&first).send().await;
    assert_eq!(expired.status, StatusCode::UNAUTHORIZED);
    assert_eq!(expired.error_code(), "unauthenticated");

    let second = app.login(PASSWORD).await;
    let sessions = app
        .call(Method::GET, "/api/sessions")
        .cookie(&second)
        .send()
        .await;
    assert_eq!(sessions.status, StatusCode::OK);
    let list = sessions.json.as_array().unwrap();
    assert_eq!(list.len(), 1, "expired session should not be listed");
    assert_eq!(list[0]["current"], json!(true));
}

#[tokio::test]
async fn logout_revokes_the_session_and_clears_the_cookie() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let logout = app
        .call(Method::POST, "/api/logout")
        .session(&cookie)
        .send()
        .await;
    assert_eq!(logout.status, StatusCode::NO_CONTENT, "{}", logout.text);
    let cleared = logout.raw_set_cookies().join("; ");
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    assert!(cleared.contains("ironpipe_session=;"), "{cleared}");

    let me = app
        .call(Method::GET, "/api/me")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(me.status, StatusCode::UNAUTHORIZED);

    // Without a session the route is private.
    let anonymous = app
        .call(Method::POST, "/api/logout")
        .origin(&app.origin())
        .send()
        .await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn changing_the_password_keeps_the_current_session_and_signs_out_others() {
    let app = TestApp::new().await;
    let first = app.setup().await;
    let second = app.login(PASSWORD).await;

    let wrong_current = app
        .call(Method::POST, "/api/password")
        .session(&first)
        .json(json!({
            "current_password": "not the password",
            "new_password": "a brand new password"
        }))
        .send()
        .await;
    assert_eq!(wrong_current.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(wrong_current.error_code(), "validation_failed");
    assert_eq!(
        wrong_current.json["error"]["issues"][0]["path"],
        json!("current_password")
    );
    assert_eq!(
        app.call(Method::GET, "/api/me")
            .cookie(&second)
            .send()
            .await
            .status,
        StatusCode::OK
    );

    let too_short = app
        .call(Method::POST, "/api/password")
        .session(&first)
        .json(json!({ "current_password": PASSWORD, "new_password": "short" }))
        .send()
        .await;
    assert_eq!(too_short.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        too_short.json["error"]["issues"][0]["path"],
        json!("new_password")
    );

    let changed = app
        .call(Method::POST, "/api/password")
        .session(&first)
        .json(json!({ "current_password": PASSWORD, "new_password": "a brand new password" }))
        .send()
        .await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.text);

    let current = app.call(Method::GET, "/api/me").cookie(&first).send().await;
    assert_eq!(current.status, StatusCode::OK);
    let other = app
        .call(Method::GET, "/api/me")
        .cookie(&second)
        .send()
        .await;
    assert_eq!(other.status, StatusCode::UNAUTHORIZED);

    let old_login = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": PASSWORD }))
        .send()
        .await;
    assert_eq!(old_login.status, StatusCode::UNAUTHORIZED);
    let new_login = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": "a brand new password" }))
        .send()
        .await;
    assert_eq!(new_login.status, StatusCode::OK);
}

#[tokio::test]
async fn sessions_list_marks_the_current_one_and_can_be_revoked() {
    let app = TestApp::new().await;
    let first = app.setup().await;
    let second = app.login(PASSWORD).await;

    let response = app
        .call(Method::GET, "/api/sessions")
        .cookie(&first)
        .send()
        .await;
    assert_eq!(response.status, StatusCode::OK);
    assert!(!response.text.contains("token_hash"));
    assert!(!response.text.contains(&second));
    let sessions = response.json.as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let current_count = sessions
        .iter()
        .filter(|session| session["current"] == json!(true))
        .count();
    assert_eq!(current_count, 1);

    let other_id = sessions
        .iter()
        .find(|session| session["current"] == json!(false))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for field in [
        "id",
        "created_at",
        "expires_at",
        "last_seen_at",
        "user_agent",
        "ip",
    ] {
        assert!(sessions[0].get(field).is_some(), "missing {field}");
    }

    let deleted = app
        .call(Method::DELETE, &format!("/api/sessions/{other_id}"))
        .session(&first)
        .send()
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let revoked = app
        .call(Method::GET, "/api/me")
        .cookie(&second)
        .send()
        .await;
    assert_eq!(revoked.status, StatusCode::UNAUTHORIZED);

    let unknown = app
        .call(
            Method::DELETE,
            "/api/sessions/00000000-0000-7000-8000-000000000000",
        )
        .session(&first)
        .send()
        .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let invalid = app
        .call(Method::DELETE, "/api/sessions/not-an-id")
        .session(&first)
        .send()
        .await;
    assert_eq!(invalid.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn deleting_the_current_session_clears_the_cookie() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let list = app
        .call(Method::GET, "/api/sessions")
        .cookie(&cookie)
        .send()
        .await;
    let id = list.json[0]["id"].as_str().unwrap().to_owned();

    let deleted = app
        .call(Method::DELETE, &format!("/api/sessions/{id}"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.raw_set_cookies().join("; ").contains("Max-Age=0"));
    assert_eq!(
        app.call(Method::GET, "/api/me")
            .cookie(&cookie)
            .send()
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn tokens_are_shown_once_and_work_as_bearer_credentials() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let created = app
        .call(Method::POST, "/api/tokens")
        .session(&cookie)
        .json(json!({ "name": "  CI deploy  " }))
        .send()
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    let value = created.json["value"].as_str().unwrap().to_owned();
    assert!(value.starts_with("ip_"));
    assert_eq!(created.json["name"], json!("CI deploy"));
    assert_eq!(created.json["last_used_at"], json!(null));
    let id = created.json["id"].as_str().unwrap().to_owned();

    let listed = app
        .call(Method::GET, "/api/tokens")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(listed.status, StatusCode::OK);
    assert!(
        !listed.text.contains(&value),
        "token value must not be listed"
    );
    assert!(!listed.text.contains("token_hash"));
    assert_eq!(listed.json.as_array().unwrap().len(), 1);

    let me = app.call(Method::GET, "/api/me").bearer(&value).send().await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json["timezone"], json!("UTC"));

    // A bearer token can change data without an Origin header.
    let via_token = app
        .call(Method::POST, "/api/tokens")
        .bearer(&value)
        .json(json!({ "name": "from token" }))
        .send()
        .await;
    assert_eq!(via_token.status, StatusCode::CREATED, "{}", via_token.text);
    let listed = app
        .call(Method::GET, "/api/tokens")
        .cookie(&cookie)
        .send()
        .await;
    let tokens = listed.json.as_array().unwrap();
    assert_eq!(tokens.len(), 2);
    let used = tokens
        .iter()
        .find(|token| token["id"] == json!(id))
        .unwrap();
    let first_used = used["last_used_at"].as_str().expect("first use recorded");
    assert_eq!(first_used, created.json["created_at"].as_str().unwrap());

    app.clock.advance(Duration::from_secs(61));
    let _ = app.call(Method::GET, "/api/me").bearer(&value).send().await;
    let listed = app
        .call(Method::GET, "/api/tokens")
        .cookie(&cookie)
        .send()
        .await;
    let used = listed
        .json
        .as_array()
        .unwrap()
        .iter()
        .find(|token| token["id"] == json!(id))
        .unwrap()
        .clone();
    let second_used = used["last_used_at"].as_str().expect("last use recorded");
    assert_ne!(second_used, first_used, "last use should advance");

    let sessions = app
        .call(Method::GET, "/api/sessions")
        .bearer(&value)
        .send()
        .await;
    assert_eq!(sessions.status, StatusCode::OK);
    assert!(
        sessions
            .json
            .as_array()
            .unwrap()
            .iter()
            .all(|session| session["current"] == json!(false))
    );

    let deleted = app
        .call(Method::DELETE, &format!("/api/tokens/{id}"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let revoked = app.call(Method::GET, "/api/me").bearer(&value).send().await;
    assert_eq!(revoked.status, StatusCode::UNAUTHORIZED);

    let unknown = app
        .call(
            Method::DELETE,
            "/api/tokens/00000000-0000-7000-8000-000000000000",
        )
        .session(&cookie)
        .send()
        .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let invalid = app
        .call(Method::DELETE, "/api/tokens/nope")
        .session(&cookie)
        .send()
        .await;
    assert_eq!(invalid.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn token_creation_validates_the_name_and_requires_auth() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let empty = app
        .call(Method::POST, "/api/tokens")
        .session(&cookie)
        .json(json!({ "name": "   " }))
        .send()
        .await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(empty.json["error"]["issues"][0]["path"], json!("name"));

    let anonymous = app
        .call(Method::POST, "/api/tokens")
        .json(json!({ "name": "x" }))
        .send()
        .await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let bad_bearer = app
        .call(Method::GET, "/api/me")
        .bearer("ip_wrong")
        .send()
        .await;
    assert_eq!(bad_bearer.status, StatusCode::UNAUTHORIZED);

    let wrong_scheme = app
        .call(Method::GET, "/api/me")
        .header(
            axum::http::HeaderName::from_static("authorization"),
            "Basic abc",
        )
        .send()
        .await;
    assert_eq!(wrong_scheme.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn logout_with_a_bearer_token_succeeds_without_a_session() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let created = app
        .call(Method::POST, "/api/tokens")
        .session(&cookie)
        .json(json!({ "name": "cli" }))
        .send()
        .await;
    let value = created.json["value"].as_str().unwrap();

    let logout = app
        .call(Method::POST, "/api/logout")
        .bearer(value)
        .send()
        .await;
    assert_eq!(logout.status, StatusCode::NO_CONTENT);
    assert!(logout.raw_set_cookies().join("; ").contains("Max-Age=0"));
    // The API token still works after logout.
    let me = app.call(Method::GET, "/api/me").bearer(value).send().await;
    assert_eq!(me.status, StatusCode::OK);
}

#[tokio::test]
async fn concurrent_wrong_logins_cannot_bypass_the_rate_limit() {
    let app = TestApp::new().await;
    app.setup().await;

    let requests = (0..10).map(|_| {
        app.call(Method::POST, "/api/login")
            .json(json!({ "password": "wrong password" }))
            .send()
    });
    let responses = futures_util::future::join_all(requests).await;

    let mut wrong = 0;
    let mut limited = 0;
    for response in responses {
        match response.status {
            StatusCode::UNAUTHORIZED => {
                assert_eq!(response.error_code(), "wrong_password");
                wrong += 1;
            }
            StatusCode::TOO_MANY_REQUESTS => {
                assert_eq!(response.error_code(), "rate_limited");
                limited += 1;
            }
            other => panic!("unexpected status {other}: {}", response.text),
        }
    }
    assert_eq!(wrong, 5, "at most five password verifications may run");
    assert_eq!(limited, 5);
}
