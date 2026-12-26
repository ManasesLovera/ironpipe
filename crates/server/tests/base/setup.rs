use std::time::Duration;

use axum::http::{Method, StatusCode};
use ironpipe_server::ConfigOverrides;
use serde_json::json;

use crate::support::TestApp;

const PASSWORD: &str = "correct horse battery";

#[tokio::test]
async fn setup_state_turns_from_required_to_done() {
    let app = TestApp::new().await;

    let before = app.get("/api/setup").await;
    assert_eq!(before.status, StatusCode::OK);
    assert_eq!(before.json["required"], json!(true));
    assert_eq!(before.json["code_required"], json!(false));

    let created = app
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "America/Santo_Domingo" }))
        .send()
        .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.text);
    assert_eq!(created.json["timezone"], json!("America/Santo_Domingo"));
    assert!(created.set_cookie_cookie().is_some(), "session cookie set");

    let after = app.get("/api/setup").await;
    assert_eq!(after.json["required"], json!(false));
    assert_eq!(after.json["code_required"], json!(false));

    let me = app
        .call(Method::GET, "/api/me")
        .cookie(&created.set_cookie_cookie().unwrap())
        .send()
        .await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json["timezone"], json!("America/Santo_Domingo"));
    for body in [&created.json, &me.json] {
        assert_eq!(body["full_name"], json!("Ada Lovelace"));
        assert_eq!(body["email"], json!("ada@example.com"));
    }
}

#[tokio::test]
async fn setup_cookie_is_httponly_lax_and_not_secure_over_http() {
    let app = TestApp::new().await;
    let response = app
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC" }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::OK);
    let cookie = response.raw_set_cookies().join("; ");
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("SameSite=Lax"), "{cookie}");
    assert!(cookie.contains("Path=/"), "{cookie}");
    assert!(cookie.contains("Max-Age="), "{cookie}");
    assert!(!cookie.contains("Secure"), "{cookie}");
}

#[tokio::test]
async fn setup_cookie_is_secure_over_https() {
    let app = TestApp::with_overrides(ConfigOverrides {
        public_url: Some("https://ironpipe.example.com".to_owned()),
        ..ConfigOverrides::default()
    })
    .await;
    let response = app
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC" }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::OK);
    let cookie = response.raw_set_cookies().join("; ");
    assert!(cookie.contains("Secure"), "{cookie}");
}

#[tokio::test]
async fn setup_can_only_succeed_once_after_setup() {
    let app = TestApp::new().await;
    app.setup().await;

    let again = app
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": "another password", "timezone": "UTC" }))
        .send()
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    assert_eq!(again.error_code(), "setup_done");
    assert!(again.set_cookie_cookie().is_none());
}

#[tokio::test]
async fn concurrent_setup_succeeds_only_once() {
    let app = TestApp::new().await;
    let body = || json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC" });

    let (first, second) = tokio::join!(
        app.call(Method::POST, "/api/setup").json(body()).send(),
        app.call(Method::POST, "/api/setup").json(body()).send(),
    );
    let mut statuses = vec![first.status, second.status];
    statuses.sort();
    assert_eq!(statuses, vec![StatusCode::OK, StatusCode::CONFLICT]);
    let (loser, winner) = if first.status == StatusCode::CONFLICT {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(loser.error_code(), "setup_done");
    assert!(winner.set_cookie_cookie().is_some());
}

#[tokio::test]
async fn setup_validates_password_and_timezone() {
    let app = TestApp::new().await;
    let response = app
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": "short", "timezone": "Mars/Olympus" }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(response.error_code(), "validation_failed");
    let issues = response.json["error"]["issues"].as_array().unwrap();
    let paths: Vec<&str> = issues
        .iter()
        .filter_map(|issue| issue["path"].as_str())
        .collect();
    assert!(paths.contains(&"password"), "{paths:?}");
    assert!(paths.contains(&"timezone"), "{paths:?}");
    assert_eq!(app.get("/api/setup").await.json["required"], json!(true));
}

#[tokio::test]
async fn setup_reports_bad_bodies_in_the_shared_format() {
    let app = TestApp::new().await;
    let malformed = app
        .call(Method::POST, "/api/setup")
        .raw_body("{not json", "application/json")
        .send()
        .await;
    assert_eq!(malformed.status, StatusCode::BAD_REQUEST);
    assert_eq!(malformed.error_code(), "malformed_request");
    assert!(malformed.json["error"]["message"].is_string());
    assert_eq!(malformed.json["error"]["run_id"], json!(null));
    assert!(malformed.json["error"]["issues"].is_array());

    let wrong_type = app
        .call(Method::POST, "/api/setup")
        .raw_body("{}", "text/plain")
        .send()
        .await;
    assert_eq!(wrong_type.status, StatusCode::BAD_REQUEST);
    assert_eq!(wrong_type.error_code(), "malformed_request");

    let array = app
        .call(Method::POST, "/api/setup")
        .json(json!("not an object"))
        .send()
        .await;
    assert_eq!(array.status, StatusCode::BAD_REQUEST);
    assert_eq!(array.error_code(), "malformed_request");
}

#[tokio::test]
async fn non_local_bind_requires_the_printed_setup_code() {
    let app = TestApp::with_overrides(ConfigOverrides {
        listen: Some("0.0.0.0:7878".parse().unwrap()),
        ..ConfigOverrides::default()
    })
    .await;
    let state = app.get("/api/setup").await;
    assert_eq!(state.json["required"], json!(true));
    assert_eq!(state.json["code_required"], json!(true));

    let code = app.state.setup_code().expect("setup code").to_owned();
    assert_eq!(code.len(), 12);

    let missing = app
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC" }))
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::FORBIDDEN);
    assert_eq!(missing.error_code(), "setup_code_invalid");

    let wrong = app
        .call(Method::POST, "/api/setup")
        .json(json!({
            "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD,
            "timezone": "UTC",
            "setup_code": "000000000000"
        }))
        .send()
        .await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    assert_eq!(wrong.error_code(), "setup_code_invalid");

    let ok = app
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC", "setup_code": code }))
        .send()
        .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text);
    assert!(ok.set_cookie_cookie().is_some());

    let after = app.get("/api/setup").await;
    assert_eq!(after.json["required"], json!(false));
    assert_eq!(after.json["code_required"], json!(false));
}

#[tokio::test]
async fn wrong_setup_codes_are_rate_limited() {
    let app = TestApp::with_overrides(ConfigOverrides {
        listen: Some("0.0.0.0:7878".parse().unwrap()),
        ..ConfigOverrides::default()
    })
    .await;
    let code = app.state.setup_code().expect("setup code").to_owned();

    for _ in 0..5 {
        let response = app
            .call(Method::POST, "/api/setup")
            .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC", "setup_code": "wrong" }))
            .send()
            .await;
        assert_eq!(response.status, StatusCode::FORBIDDEN);
    }
    let limited = app
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC", "setup_code": code }))
        .send()
        .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.error_code(), "rate_limited");
    assert!(limited.header("retry-after").is_some());

    app.clock.advance(Duration::from_secs(60));
    let ok = app
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC", "setup_code": code }))
        .send()
        .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text);
}

#[tokio::test]
async fn local_setup_does_not_need_a_code() {
    let app = TestApp::new().await;
    assert!(app.state.setup_code().is_none());
    let ok = app
        .call(Method::POST, "/api/setup")
        .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC", "setup_code": "ignored" }))
        .send()
        .await;
    assert_eq!(ok.status, StatusCode::OK);
}

#[tokio::test]
async fn concurrent_wrong_setup_codes_cannot_bypass_the_rate_limit() {
    let app = TestApp::with_overrides(ConfigOverrides {
        listen: Some("0.0.0.0:7878".parse().unwrap()),
        ..ConfigOverrides::default()
    })
    .await;

    let requests = (0..10).map(|_| {
        app.call(Method::POST, "/api/setup")
            .json(json!({
                "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD,
                "timezone": "UTC",
                "setup_code": "wrong"
            }))
            .send()
    });
    let responses = futures_util::future::join_all(requests).await;

    let mut rejected = 0;
    let mut limited = 0;
    for response in responses {
        match response.status {
            StatusCode::FORBIDDEN => {
                assert_eq!(response.error_code(), "setup_code_invalid");
                rejected += 1;
            }
            StatusCode::TOO_MANY_REQUESTS => {
                assert_eq!(response.error_code(), "rate_limited");
                limited += 1;
            }
            other => panic!("unexpected status {other}: {}", response.text),
        }
    }
    assert_eq!(rejected, 5, "only five setup code checks may run");
    assert_eq!(limited, 5);
    assert_eq!(app.get("/api/setup").await.json["required"], json!(true));
}

#[tokio::test]
async fn setup_requires_a_valid_name_and_email() {
    let app = TestApp::new().await;
    let long_name = "a".repeat(121);
    let long_email = format!("{}@example.com", "a".repeat(243));
    let cases = [
        (None, None),
        (Some("   "), Some("")),
        (Some(long_name.as_str()), Some(long_email.as_str())),
        (Some(""), Some("ada")),
        (Some(""), Some("@example.com")),
        (Some(""), Some("ada@example")),
        (Some(""), Some("ada@.com")),
        (Some(""), Some("ada@example.")),
        (Some(""), Some("ada@@example.com")),
        (Some(""), Some("ada lovelace@example.com")),
    ];
    for (full_name, email) in cases {
        let mut body = json!({ "password": PASSWORD, "timezone": "UTC" });
        if let Some(full_name) = full_name {
            body["full_name"] = json!(full_name);
        }
        if let Some(email) = email {
            body["email"] = json!(email);
        }
        let response = app.call(Method::POST, "/api/setup").json(body).send().await;
        assert_eq!(
            response.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{email:?}"
        );
        let paths: Vec<_> = response.json["error"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|issue| issue["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, ["full_name", "email"], "{email:?}");
    }
    assert_eq!(app.get("/api/setup").await.json["required"], json!(true));
}

#[tokio::test]
async fn setup_trims_the_profile_and_counts_characters() {
    let app = TestApp::new().await;
    let name = "é".repeat(120);
    let created = app
        .call(Method::POST, "/api/setup")
        .json(json!({
            "full_name": format!("  {name}  "),
            "email": " a@b.co ",
            "password": PASSWORD,
            "timezone": "UTC",
        }))
        .send()
        .await;
    assert_eq!(created.status, StatusCode::OK, "{}", created.text);
    assert_eq!(created.json["full_name"], json!(name));
    assert_eq!(created.json["email"], json!("a@b.co"));
}
