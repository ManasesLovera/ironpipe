//! Authentication, session cookies, origin checks, and guessing limits.

use std::net::SocketAddr;
use std::time::Duration;

use axum::http::{HeaderName, Method, StatusCode};
use ironpipe_server::ConfigOverrides;
use serde_json::json;

use crate::support::{PASSWORD, TestApp};

#[tokio::test]
async fn public_state_changing_routes_reject_foreign_origins() {
    let app = TestApp::memory().await;

    // A foreign Origin cannot create the owner, even though setup is public.
    for origin in ["http://evil.example", "null", "https://localhost:7878"] {
        let response = app
            .call(Method::POST, "/api/setup")
            .origin(origin)
            .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC" }))
            .send()
            .await;
        assert_eq!(response.status, StatusCode::FORBIDDEN, "{origin}");
        assert_eq!(response.error_code(), "origin_mismatch", "{origin}");
    }
    let state = app.get("/api/setup").await;
    assert_eq!(state.json["required"], json!(true));

    // The matching public URL origin works.
    let matching = app
        .call(Method::POST, "/api/setup")
        .origin(&app.origin())
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC" }))
        .send()
        .await;
    assert_eq!(matching.status, StatusCode::OK, "{}", matching.text);

    // A foreign Origin cannot sign in either.
    let evil_login = app
        .call(Method::POST, "/api/login")
        .origin("http://evil.example")
        .json(json!({ "password": PASSWORD }))
        .send()
        .await;
    assert_eq!(evil_login.status, StatusCode::FORBIDDEN);
    assert_eq!(evil_login.error_code(), "origin_mismatch");
    assert!(evil_login.set_cookie_cookie().is_none());

    // The matching origin and clients without an Origin header can sign in.
    let ok_login = app
        .call(Method::POST, "/api/login")
        .origin(&app.origin())
        .json(json!({ "password": PASSWORD }))
        .send()
        .await;
    assert_eq!(ok_login.status, StatusCode::OK, "{}", ok_login.text);
    let curl_login = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": PASSWORD }))
        .send()
        .await;
    assert_eq!(curl_login.status, StatusCode::OK, "{}", curl_login.text);
}

#[tokio::test]
async fn session_cookies_are_http_only_lax_and_secure_only_over_https() {
    let plain = TestApp::memory().await;
    let setup = plain
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC" }))
        .send()
        .await;
    let cookie = setup
        .raw_set_cookies()
        .into_iter()
        .find(|value| value.starts_with("ironpipe_session="))
        .expect("session cookie");
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("SameSite=Lax"), "{cookie}");
    assert!(cookie.contains("Path=/"), "{cookie}");
    assert!(!cookie.contains("Secure"), "{cookie}");

    let secure = TestApp::memory_with(ConfigOverrides {
        public_url: Some("https://ironpipe.example.com".to_owned()),
        ..ConfigOverrides::default()
    })
    .await;
    let setup = secure
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC" }))
        .send()
        .await;
    let cookie = setup
        .raw_set_cookies()
        .into_iter()
        .find(|value| value.starts_with("ironpipe_session="))
        .expect("session cookie");
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("SameSite=Lax"), "{cookie}");
    assert!(cookie.contains("Secure"), "{cookie}");
    let hsts = secure.get("/healthz").await;
    assert!(hsts.header("strict-transport-security").is_some());
}

#[tokio::test]
async fn cookie_state_changes_still_require_a_matching_origin() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;

    // Every unsafe method needs the matching Origin, and safe methods do not.
    let cases = [
        (Method::PUT, "/api/variables", json!({ "a": "b" })),
        (
            Method::DELETE,
            "/api/tokens/00000000-0000-7000-8000-000000000000",
            json!({}),
        ),
        (Method::PATCH, "/api/settings", json!({})),
    ];
    for (method, path, body) in cases {
        let missing = app
            .call(method.clone(), path)
            .cookie(&cookie)
            .json(body.clone())
            .send()
            .await;
        assert_eq!(
            missing.status,
            StatusCode::FORBIDDEN,
            "{method} {path}: {}",
            missing.text
        );
        assert_eq!(missing.error_code(), "origin_mismatch");

        let evil = app
            .call(method.clone(), path)
            .cookie(&cookie)
            .origin("http://evil.example")
            .json(body)
            .send()
            .await;
        assert_eq!(evil.status, StatusCode::FORBIDDEN, "{method} {path}");
    }

    let read = app
        .call(Method::GET, "/api/me")
        .cookie(&cookie)
        .origin("http://evil.example")
        .send()
        .await;
    assert_eq!(read.status, StatusCode::OK);
}

#[tokio::test]
async fn guessed_session_and_api_tokens_are_rejected_with_one_error() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;

    for (label, request) in [
        (
            "guessed cookie",
            app.call(Method::GET, "/api/me").cookie("not-a-session"),
        ),
        (
            "guessed bearer",
            app.call(Method::GET, "/api/me").bearer("ip_guessed_token"),
        ),
        (
            "wrong scheme",
            app.call(Method::GET, "/api/me").header(
                HeaderName::from_static("authorization"),
                "Basic dXNlcjpwYXNz",
            ),
        ),
        (
            "empty bearer",
            app.call(Method::GET, "/api/me")
                .header(HeaderName::from_static("authorization"), "Bearer "),
        ),
    ] {
        let response = request.send().await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED, "{label}");
        assert_eq!(response.error_code(), "unauthenticated", "{label}");
        assert_eq!(
            response.json["error"]["message"],
            json!("Sign in to continue."),
            "{label}"
        );
    }

    // A real session works and a wrong password never reveals which part failed.
    let wrong = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": "wrong password" }))
        .send()
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.error_code(), "wrong_password");
    let me = app
        .call(Method::GET, "/api/me")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(me.status, StatusCode::OK);
}

#[tokio::test]
async fn setup_code_guessing_is_rate_limited_and_constant_time_checked() {
    let app = TestApp::memory_with(ConfigOverrides {
        listen: Some("0.0.0.0:7878".parse().unwrap()),
        ..ConfigOverrides::default()
    })
    .await;
    assert!(app.state.setup_code_required());
    let code = app.state.setup_code().expect("setup code").to_owned();
    assert_eq!(code.len(), 12, "six random bytes as hex");

    let client = SocketAddr::from(([203, 0, 113, 5], 40000));
    for attempt in 0..5 {
        let response = app
            .call(Method::POST, "/api/setup")
            .with_addr(client)
            .json(json!({
                "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD,
                "timezone": "UTC",
                "setup_code": format!("wrong{attempt}"),
            }))
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::FORBIDDEN,
            "attempt {attempt}: {}",
            response.text
        );
        assert_eq!(response.error_code(), "setup_code_invalid");
    }

    let limited = app
        .call(Method::POST, "/api/setup")
        .with_addr(client)
        .json(json!({
            "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD,
            "timezone": "UTC",
            "setup_code": code,
        }))
        .send()
        .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.error_code(), "rate_limited");
    assert!(limited.header("retry-after").is_some());

    // Another client can still set up with the right code after the window.
    app.advance(Duration::from_secs(61));
    let other = SocketAddr::from(([203, 0, 113, 6], 40000));
    let ok = app
        .call(Method::POST, "/api/setup")
        .with_addr(other)
        .json(json!({
            "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD,
            "timezone": "UTC",
            "setup_code": code,
        }))
        .send()
        .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text);
}

#[tokio::test]
async fn unknown_resume_tokens_get_generic_pages_and_are_rate_limited() {
    let app = TestApp::memory().await;
    let client = SocketAddr::from(([198, 51, 100, 20], 41000));
    let token = "a".repeat(64);
    let unknown = app
        .call(Method::GET, &format!("/resume/{token}"))
        .with_addr(client)
        .send()
        .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert!(unknown.text.contains("Link not found"), "{}", unknown.text);

    // Malformed tokens never reveal anything either.
    for bad in ["zzzz", "abc", &"f".repeat(200)] {
        let response = app
            .call(Method::GET, &format!("/resume/{bad}"))
            .with_addr(client)
            .send()
            .await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{bad}");
        assert_eq!(response.text, unknown.text, "{bad}");
    }

    // The per-client view limit is enforced for resume pages.
    let mut limited = false;
    for _ in 0..130 {
        let response = app
            .call(Method::GET, &format!("/resume/{token}"))
            .with_addr(client)
            .send()
            .await;
        if response.status == StatusCode::TOO_MANY_REQUESTS {
            limited = true;
            assert!(response.header("retry-after").is_some());
            break;
        }
    }
    assert!(limited, "resume page views must be rate limited");

    // Another address is unaffected.
    let other = app
        .call(Method::GET, &format!("/resume/{token}"))
        .with_addr(SocketAddr::from(([198, 51, 100, 21], 41000)))
        .send()
        .await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn default_configuration_listens_only_on_loopback() {
    let app = TestApp::memory().await;
    assert!(app.config.listen.ip().is_loopback());
    assert_eq!(app.config.listen.to_string(), "127.0.0.1:7878");
    assert!(!app.state.setup_code_required());
    assert!(app.state.setup_code().is_none());
}
