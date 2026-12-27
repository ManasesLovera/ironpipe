//! Availability, shared password, origins, headers, and request limits.

use axum::http::{HeaderName, Method, StatusCode, header};
use serde_json::{Value, json};

use crate::support::{Reply, TestApp, model, say};

fn path(agent: &Value, rest: &str) -> String {
    format!("/agent/{}{rest}", agent["slug"].as_str().unwrap())
}

fn origin(value: &str) -> Vec<(HeaderName, String)> {
    vec![(header::ORIGIN, value.to_owned())]
}

async fn send(app: &TestApp, agent: &Value, headers: &[(HeaderName, String)]) -> Reply {
    app.send(
        Method::POST,
        &path(agent, "/message"),
        headers,
        Some(json!({ "message": "hi" })),
    )
    .await
}

async fn page(app: &TestApp, agent: &Value, headers: &[(HeaderName, String)]) -> Reply {
    app.send(Method::GET, &path(agent, ""), headers, None).await
}

async fn unlock(app: &TestApp, agent: &Value, password: &str, query: &str) -> Reply {
    let response = app
        .raw(
            Method::POST,
            &path(agent, &format!("/unlock{query}")),
            &[],
            Some(format!("password={password}").into_bytes()),
        )
        .await;
    Reply::read(response).await
}

fn cookie(reply: &Reply) -> Vec<(HeaderName, String)> {
    let value = reply.headers[header::SET_COOKIE].to_str().unwrap();
    vec![(header::COOKIE, value.split(';').next().unwrap().to_owned())]
}

#[tokio::test]
async fn only_an_enabled_web_channel_of_an_existing_agent_is_served() {
    let app = TestApp::new().await;
    let server = model(vec![say("Hello.")]).await;
    let mut agent = app.web_agent(&server, json!({})).await;

    let reply = page(&app, &agent, &[]).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.text.contains("Helper"));
    for script in ["/widget.js", "/chat.js"] {
        let reply = app
            .send(Method::GET, &path(&agent, script), &[], None)
            .await;
        assert_eq!(reply.status, StatusCode::OK);
        assert!(
            reply.headers[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("application/javascript")
        );
    }

    let unknown = json!({ "slug": "nobody" });
    agent["channels"][0]["enabled"] = json!(false);
    let disabled = app.save(&agent).await.json;
    for agent in [&unknown, &disabled] {
        for rest in ["", "/widget.js", "/chat.js"] {
            let reply = app.send(Method::GET, &path(agent, rest), &[], None).await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "{rest}");
        }
        assert_eq!(send(&app, agent, &[]).await.status, StatusCode::NOT_FOUND);
        let reply = unlock(&app, agent, "x", "").await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn an_agent_without_a_model_shows_a_setup_message() {
    let app = TestApp::new().await;
    let mut agent = app.agent("Unset").await;
    agent["channels"] = json!([{ "kind": "web", "enabled": true, "config": {} }]);
    let agent = app.save(&agent).await.json;

    let reply = page(&app, &agent, &[]).await;
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(reply.text.contains("not set up yet"));
    let reply = send(&app, &agent, &[]).await;
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    let reply = app
        .send(Method::GET, &path(&agent, "/widget.js"), &[], None)
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn headers_and_origins_follow_the_allowed_list() {
    let app = TestApp::new().await;
    let server = model(vec![say("Hello.")]).await;
    let mut agent = app.web_agent(&server, json!({})).await;

    let reply = page(&app, &agent, &[]).await;
    let csp = reply.headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(
        csp.contains("default-src 'none'; script-src 'self';"),
        "{csp}"
    );
    assert!(csp.contains("frame-ancestors 'self';"), "{csp}");
    assert_eq!(reply.headers[header::X_FRAME_OPTIONS], "DENY");
    assert!(!reply.text.contains("<script>"));
    let foreign = origin("https://shop.example");
    assert_eq!(
        send(&app, &agent, &foreign).await.status,
        StatusCode::FORBIDDEN
    );

    agent["channels"][0]["config"] = json!({ "allowed_origins": "https://shop.example" });
    let agent = app.save(&agent).await.json;
    let reply = page(&app, &agent, &[]).await;
    let csp = reply.headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(
        csp.contains("frame-ancestors 'self' https://shop.example;"),
        "{csp}"
    );
    assert_eq!(reply.headers[header::X_FRAME_OPTIONS], "");
    assert_eq!(send(&app, &agent, &foreign).await.status, StatusCode::OK);
    for refused in ["https://evil.example", "null"] {
        let reply = send(&app, &agent, &origin(refused)).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{refused}");
    }

    let widget = app
        .send(Method::GET, &path(&agent, "/widget.js"), &[], None)
        .await;
    for part in [
        r#""allowed":["https://shop.example"]"#,
        r#""slug":"helper""#,
        "config.allowed.indexOf(window.location.origin) === -1",
        "?embed=1",
        "Close chat",
    ] {
        assert!(widget.text.contains(part), "{part}");
    }
}

#[tokio::test]
async fn a_password_protects_the_page_and_messages() {
    let app = TestApp::new().await;
    let server = model(vec![say("Hello.")]).await;
    let credential = app
        .credential("bearer", json!({ "token": "open-sesame" }))
        .await;
    let config = json!({ "access": "password", "password_credential": credential });
    let agent = app.web_agent(&server, config).await;

    let locked = page(&app, &agent, &[]).await;
    assert!(locked.text.contains("Enter the shared password"));
    assert!(!locked.text.contains("agent-chat"));
    assert_eq!(
        send(&app, &agent, &[]).await.status,
        StatusCode::UNAUTHORIZED
    );
    let forged = vec![(
        header::COOKIE,
        format!("ironpipe_agent_a_{}=00", agent["id"].as_str().unwrap()),
    )];
    assert_eq!(
        send(&app, &agent, &forged).await.status,
        StatusCode::UNAUTHORIZED
    );

    for _ in 0..5 {
        let reply = unlock(&app, &agent, "wrong", "").await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert!(!reply.headers.contains_key(header::SET_COOKIE));
    }
    let limited = unlock(&app, &agent, "open-sesame", "").await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.headers[header::RETRY_AFTER], "60");

    app.clock.advance(std::time::Duration::from_secs(61));
    let opened = unlock(&app, &agent, "open-sesame", "?embed=1").await;
    assert_eq!(opened.status, StatusCode::SEE_OTHER);
    assert_eq!(opened.headers[header::LOCATION], path(&agent, "?embed=1"));
    let set = opened.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(
        set.contains("HttpOnly") && set.contains("SameSite=Lax"),
        "{set}"
    );
    assert!(!set.contains("open-sesame"));

    let cookie = cookie(&opened);
    assert!(
        page(&app, &agent, &cookie)
            .await
            .text
            .contains("agent-chat")
    );
    assert_eq!(send(&app, &agent, &cookie).await.status, StatusCode::OK);
}

#[tokio::test]
async fn https_with_allowed_origins_uses_cross_site_cookies() {
    let app = TestApp::at(Some("https://pipe.example")).await;
    let server = model(vec![say("Hello.")]).await;
    let config = json!({ "allowed_origins": "https://shop.example" });
    let agent = app.web_agent(&server, config).await;
    let reply = send(&app, &agent, &origin("https://pipe.example")).await;
    let set = reply.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(
        set.contains("SameSite=None") && set.contains("Secure"),
        "{set}"
    );
}

#[tokio::test]
async fn messages_are_limited_in_size_and_rate() {
    let app = TestApp::new().await;
    let server = model(vec![say("Hello.")]).await;
    let agent = app.web_agent(&server, json!({})).await;
    let post = async |body: Value| {
        app.send(Method::POST, &path(&agent, "/message"), &[], Some(body))
            .await
    };

    let large = post(json!({ "message": "a".repeat(16 * 1024) })).await;
    assert_eq!(large.status, StatusCode::PAYLOAD_TOO_LARGE);
    for message in ["  ".to_owned(), "é".repeat(4_001)] {
        let reply = post(json!({ "message": message })).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let reply = post(json!({ "text": "hi" })).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);

    let longest = post(json!({ "message": "é".repeat(4_000) })).await;
    assert_eq!(longest.status, StatusCode::OK);
    for _ in 1..20 {
        assert_eq!(
            post(json!({ "message": "hi" })).await.status,
            StatusCode::OK
        );
    }
    let limited = post(json!({ "message": "hi" })).await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.headers[header::RETRY_AFTER], "60");
}
