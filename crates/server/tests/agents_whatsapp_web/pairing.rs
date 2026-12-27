//! The endpoints, the pairing states, and the session files.

use axum::http::{Method, StatusCode};
use ironpipe_server::{WhatsAppWebEvent, WhatsAppWebFault, WhatsAppWebMode};
use serde_json::{Value, json};

use crate::support::{ME, TestApp, at, model, say};

#[tokio::test]
async fn pairing_shows_rotating_codes_until_connected() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, true).await;
    let idle = json!({ "state": "disconnected", "qr": null, "me": null, "error": null });
    assert_eq!(app.status(&channel).await, idle);
    assert_eq!(app.transport.count(), 0, "nothing connects before pairing");

    assert_eq!(app.pair(&channel).await["state"], "pairing");
    let first = app.transport.connection(0).await;
    assert_eq!(first.mode, WhatsAppWebMode::Pair);
    first.emit(WhatsAppWebEvent::Qr("one".into())).await;
    let status = app.wait_status(&channel, "qr", json!("one")).await;
    assert_eq!(status["state"], "pairing");
    first.emit(WhatsAppWebEvent::Qr("two".into())).await;
    app.wait_status(&channel, "qr", json!("two")).await;

    // Pairing again starts over with new codes.
    assert_eq!(app.pair(&channel).await["qr"], Value::Null);
    let second = app.transport.connection(1).await;
    assert!(first.is_closed());

    // WhatsApp closes the stream after a scan; the reconnect is immediate.
    second.emit(WhatsAppWebEvent::Paired).await;
    second.emit(WhatsAppWebEvent::Closed).await;
    let third = app.transport.connection(2).await;
    assert_eq!(third.mode, WhatsAppWebMode::Resume);
    assert_eq!(app.status(&channel).await["state"], "pairing");
    third.connected().await;
    let status = app.wait_status(&channel, "state", json!("connected")).await;
    assert_eq!(
        status,
        json!({ "state": "connected", "qr": null, "me": ME, "error": null })
    );

    // Pairing while connected changes nothing.
    assert_eq!(app.pair(&channel).await["state"], "connected");
    assert_eq!(app.transport.count(), 3);
    assert!(!third.is_closed());

    third.emit(WhatsAppWebEvent::Closed).await;
    let status = app
        .wait_status(&channel, "state", json!("disconnected"))
        .await;
    assert_eq!(status["me"], Value::Null);
    assert!(status["error"].is_string());
    app.clock.slept_until(at(2)).await;
    app.clock.fake.set(at(2));
    app.transport.connection(3).await;
    app.stop().await;
}

#[tokio::test]
async fn an_expired_code_and_a_final_stop_are_not_retried() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, true).await;

    app.pair(&channel).await;
    let first = app.transport.connection(0).await;
    first.emit(WhatsAppWebEvent::Qr("one".into())).await;
    first.emit(WhatsAppWebEvent::QrExpired).await;
    let status = app
        .wait_status(&channel, "state", json!("disconnected"))
        .await;
    assert_eq!(status["qr"], Value::Null);
    assert!(status["error"].as_str().unwrap().contains("expired"));
    assert!(first.is_closed());

    let second = app.online(&channel).await;
    second
        .emit(WhatsAppWebEvent::Stopped(WhatsAppWebFault::Replaced))
        .await;
    let status = app
        .wait_status(&channel, "state", json!("disconnected"))
        .await;
    assert!(
        status["error"]
            .as_str()
            .unwrap()
            .contains("Another connection")
    );
    assert!(second.is_closed());
    assert!(app.session_dir(&channel).join("session.db").exists());
    app.clock.fake.set(at(3_600));

    // The saved session is reused, not wiped.
    app.pair(&channel).await;
    let third = app.transport.connection(2).await;
    assert_eq!(std::fs::read(&third.session).unwrap(), b"paired");
    assert_eq!(app.transport.count(), 3);

    // Unlinked from the phone.
    third.emit(WhatsAppWebEvent::LoggedOut).await;
    app.wait_removed(&app.session_dir(&channel)).await;
    let status = app
        .wait_status(&channel, "state", json!("disconnected"))
        .await;
    assert!(status["error"].as_str().unwrap().contains("logged"));
    assert!(third.is_closed());
    app.stop().await;
}

#[tokio::test]
async fn logout_unlinks_and_removes_the_private_files() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, true).await;
    let connection = app.online(&channel).await;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let dir = app.session_dir(&channel);
        assert_eq!(mode(&dir.join("session.db")), 0o600);
        for dir in [
            &dir,
            &app.data_dir().join("agents/whatsapp-web"),
            &app.data_dir().join("agents"),
        ] {
            assert_eq!(mode(dir), 0o700, "{}", dir.display());
        }
    }

    let status = app.logout(&channel).await;

    assert_eq!(
        status,
        json!({ "state": "disconnected", "qr": null, "me": null, "error": null })
    );
    assert!(
        connection
            .logged_out
            .load(std::sync::atomic::Ordering::SeqCst)
    );
    assert!(connection.is_closed());
    assert!(!app.session_dir(&channel).exists());
    app.stop().await;
}

#[tokio::test]
async fn endpoints_reject_what_they_cannot_serve() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, false).await;
    let other = app.channel("Other", &server, true).await;

    let (status, body) = app.call(Method::POST, &channel.path("pair"), None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "channel_disabled");
    assert_eq!(app.status(&channel).await["state"], "disconnected");
    assert_eq!(app.logout(&channel).await["state"], "disconnected");

    let unknown = "00000000-0000-7000-8000-000000000001";
    for (agent, id) in [
        (channel.agent_id.as_str(), unknown),
        (unknown, channel.id.as_str()),
        (channel.agent_id.as_str(), other.id.as_str()),
        ("x", "y"),
    ] {
        let path = format!("/api/agents/{agent}/channels/{id}/status");
        let (status, _) = app.call(Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }

    let mut web = other.agent.clone();
    web["channels"] = json!([{ "id": other.id, "kind": "api", "enabled": true, "config": {} }]);
    app.save(&web).await;
    for (verb, action) in [
        (Method::POST, "pair"),
        (Method::GET, "status"),
        (Method::POST, "logout"),
    ] {
        let (status, body) = app.call(verb, &other.path(action), None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{action}");
        assert_eq!(body["error"]["code"], "wrong_channel_kind");
    }

    app.sign_out();
    for (verb, action) in [
        (Method::POST, "pair"),
        (Method::GET, "status"),
        (Method::POST, "logout"),
    ] {
        let (status, _) = app.call(verb, &channel.path(action), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{action}");
    }
    assert_eq!(app.transport.count(), 0);
    app.stop().await;
}
