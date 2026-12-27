//! Verification, signatures, channel lookup, and the rate limit.

use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use serde_json::json;

use crate::support::{
    Channel, INSTAGRAM, TestApp, VERIFY_TOKEN, WHATSAPP, sign, wa_text, whatsapp,
};

async fn subscribe(
    app: &TestApp,
    channel: &Channel,
    mode: &str,
    token: &str,
) -> (StatusCode, String) {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("hub.mode", mode)
        .append_pair("hub.verify_token", token)
        .append_pair("hub.challenge", "1158201444")
        .finish();
    let request = Request::builder()
        .uri(format!("{}?{query}", channel.path))
        .body(Body::empty())
        .unwrap();
    let (status, headers, text) = app.request(request).await;
    if status == StatusCode::OK {
        let kind = headers[header::CONTENT_TYPE].to_str().unwrap();
        assert!(kind.starts_with("text/plain"), "{kind}");
    }
    (status, text)
}

#[tokio::test]
async fn verification_returns_the_challenge_only_for_the_right_token() {
    let app = TestApp::new().await;
    for kind in [WHATSAPP, INSTAGRAM] {
        let channel = app.channel(kind, true).await;
        let (status, text) = subscribe(&app, &channel, "subscribe", VERIFY_TOKEN).await;
        assert_eq!((status, text.as_str()), (StatusCode::OK, "1158201444"));

        for (mode, token) in [
            ("subscribe", "wrong"),
            ("subscribe", ""),
            ("other", VERIFY_TOKEN),
        ] {
            let (status, text) = subscribe(&app, &channel, mode, token).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert!(!text.contains(VERIFY_TOKEN) && !text.contains("1158201444"));
        }
    }
}

#[tokio::test]
async fn only_a_correct_signature_is_accepted() {
    let app = TestApp::new().await;
    let channel = app.channel(WHATSAPP, true).await;
    let body = whatsapp(json!([wa_text("1", "18095550100", "hello")]))
        .to_string()
        .into_bytes();
    let good = sign(&body);
    let bare = good.trim_start_matches("sha256=").to_owned();
    let mut tampered = body.clone();
    tampered.push(b' ');

    for (body, signature) in [
        (body.clone(), None),
        (body.clone(), Some(bare.as_str())),
        (body.clone(), Some("sha256=00")),
        (body.clone(), Some("sha256=zz")),
        (tampered, Some(good.as_str())),
    ] {
        let (status, _, _) = app.deliver_raw(&channel, body, signature).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{signature:?}");
    }
    assert!(app.sessions(&channel).await.is_empty());

    let (status, _, _) = app.deliver_raw(&channel, body, Some(&good)).await;
    assert_eq!(status, StatusCode::OK);
    app.sends(1).await;
}

#[tokio::test]
async fn missing_disabled_and_other_channels_are_not_found() {
    let app = TestApp::new().await;
    let disabled = app.channel(WHATSAPP, false).await;
    let missing = Channel {
        agent_id: disabled.agent_id,
        path: "/agent-hook/0198c000-0000-7000-8000-000000000000".into(),
    };
    let malformed = Channel {
        agent_id: disabled.agent_id,
        path: "/agent-hook/nope".into(),
    };
    for channel in [&disabled, &missing, &malformed] {
        let (status, _) = subscribe(&app, channel, "subscribe", VERIFY_TOKEN).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let body = b"{}".to_vec();
        let signature = sign(&body);
        let (status, _, _) = app.deliver_raw(channel, body, Some(&signature)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    // A channel of another kind does not use this route.
    let mut agent = app.channel(INSTAGRAM, true).await;
    let stored = ironpipe_core::store::AgentStore::get_agent(&*app.store, agent.agent_id)
        .await
        .unwrap()
        .unwrap();
    let mut web = stored.channels[0].clone();
    web.kind = ironpipe_core::AgentChannelKind::Api;
    ironpipe_core::store::AgentStore::put_agent_channel(
        &*app.store,
        agent.agent_id,
        web.clone(),
        stored.updated_at,
    )
    .await
    .unwrap();
    agent.path = format!("/agent-hook/{}", web.id);
    let (status, _) = subscribe(&app, &agent, "subscribe", VERIFY_TOKEN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn large_bodies_and_bodies_that_are_not_json() {
    let app = TestApp::new().await;
    let channel = app.channel(WHATSAPP, true).await;
    let body = vec![b' '; 1024 * 1024 + 1];
    let signature = sign(&body);
    let (status, _, _) = app.deliver_raw(&channel, body, Some(&signature)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    let signature = sign(b"not json");
    let (status, _, _) = app
        .deliver_raw(&channel, b"not json".to_vec(), Some(&signature))
        .await;
    assert_eq!(status, StatusCode::OK);

    let request = Request::builder()
        .method(Method::DELETE)
        .uri(&channel.path)
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.request(request).await.0, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn a_channel_takes_120_signed_requests_a_minute() {
    let app = TestApp::new().await;
    let channel = app.channel(WHATSAPP, true).await;
    // Unsigned requests do not use up the limit.
    for _ in 0..5 {
        let (status, _, _) = app.deliver_raw(&channel, b"{}".to_vec(), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    for _ in 0..120 {
        app.deliver(&channel, &json!({})).await;
    }
    let signature = sign(b"{}");
    let (status, headers, _) = app
        .deliver_raw(&channel, b"{}".to_vec(), Some(&signature))
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(headers[header::RETRY_AFTER], "60");

    let other = app.channel(INSTAGRAM, true).await;
    app.deliver(&other, &json!({})).await;
}
