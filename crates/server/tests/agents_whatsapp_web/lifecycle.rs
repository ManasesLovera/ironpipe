//! Startup, agent changes, reconnects, and shutdown.

use std::sync::atomic::Ordering;
use std::time::Duration;

use ironpipe_server::{WhatsAppWebEvent, WhatsAppWebMode};
use serde_json::json;

use crate::support::{CHAT, TestApp, at, model, say, until};

#[tokio::test]
async fn startup_resumes_paired_channels_and_removes_orphans() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let paired = app.channel("Paired", &server, true).await;
    let unpaired = app.channel("Unpaired", &server, true).await;
    let off = app.channel("Off", &server, true).await;
    let first = app.online(&paired).await;
    let third = app.online(&off).await;
    let mut disabled = off.agent.clone();
    disabled["channels"][0]["enabled"] = false.into();
    app.save(&disabled).await;
    until("the disabled channel", async || {
        third.is_closed().then_some(())
    })
    .await;

    let orphan = app
        .data_dir()
        .join("agents/whatsapp-web/00000000-0000-7000-8000-000000000009");
    app.restart(|data| {
        std::fs::create_dir_all(
            data.join("agents/whatsapp-web/00000000-0000-7000-8000-000000000009"),
        )
        .unwrap();
    })
    .await;

    assert!(first.is_closed(), "shutdown closes connections");
    let resumed = app.transport.connection(2).await;
    assert_eq!(resumed.mode, WhatsAppWebMode::Resume);
    assert_eq!(resumed.session, app.session_dir(&paired).join("session.db"));
    app.wait_removed(&orphan).await;
    assert_eq!(app.status(&unpaired).await["state"], "disconnected");
    assert!(app.session_dir(&off).exists(), "disabled sessions are kept");
    app.stop().await;
    assert!(resumed.is_closed());
    assert_eq!(app.transport.count(), 3);
}

#[tokio::test]
async fn edits_disabling_and_deletion_apply() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, true).await;
    let first = app.online(&channel).await;

    let mut agent = channel.agent.clone();
    agent["description"] = "renamed".into();
    let mut agent = app.save(&agent).await;
    // A request is handled only after the change.
    app.pair(&channel).await;
    assert!(!first.is_closed());
    assert_eq!(app.transport.count(), 1);

    agent["channels"][0]["enabled"] = false.into();
    let mut agent = app.save(&agent).await;
    until("the close", async || first.is_closed().then_some(())).await;
    assert_eq!(app.status(&channel).await["state"], "disconnected");
    assert!(app.session_dir(&channel).join("session.db").exists());

    agent["channels"][0]["enabled"] = true.into();
    let mut agent = app.save(&agent).await;
    let second = app.transport.connection(1).await;
    assert_eq!(second.mode, WhatsAppWebMode::Resume);

    // Removing the channel.
    agent["channels"] = json!([]);
    app.save(&agent).await;
    app.wait_removed(&app.session_dir(&channel)).await;
    assert!(second.is_closed());

    // Deleting the agent.
    let gone = app.channel("Gone", &server, true).await;
    let third = app.online(&gone).await;
    app.delete(&gone).await;
    app.wait_removed(&app.session_dir(&gone)).await;
    assert!(third.is_closed());
    app.stop().await;
}

#[tokio::test]
async fn reconnects_wait_longer_each_time_up_to_the_limit() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, true).await;
    let first = app.online(&channel).await;

    app.transport.failures.store(9, Ordering::SeqCst);
    first.emit(WhatsAppWebEvent::Closed).await;
    let mut now = 0;
    let delays = [2, 4, 8, 16, 32, 64, 128, 256, 300, 300];
    for (attempts, delay) in (1..).zip(delays) {
        app.clock.slept_until(at(now + delay)).await;
        assert_eq!(app.transport.attempts.load(Ordering::SeqCst), attempts);
        now += delay;
        app.clock.fake.set(at(now));
        until("the next attempt", async || {
            (app.transport.attempts.load(Ordering::SeqCst) == attempts + 1).then_some(())
        })
        .await;
    }

    // Signing in resets the delay.
    let second = app.transport.connection(1).await;
    second.connected().await;
    app.wait_status(&channel, "state", json!("connected")).await;
    second.emit(WhatsAppWebEvent::Closed).await;
    app.clock.slept_until(at(now + 2)).await;

    // Stopping during the wait ends at once.
    app.stop().await;
    assert_eq!(app.transport.count(), 2);
}

#[tokio::test]
async fn stopping_during_a_turn_stores_its_end() {
    let server = model(vec![say("late").set_delay(Duration::from_secs(60))]).await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, true).await;
    let connection = app.online(&channel).await;
    connection.text("1", CHAT, "hello").await;
    until("the model call", async || {
        (!server.received_requests().await.unwrap().is_empty()).then_some(())
    })
    .await;

    app.stop().await;

    let messages = app.messages(&channel).await;
    assert_eq!(messages.len(), 2);
    assert!(messages[1].error.is_some());
    assert!(connection.sent().is_empty());
    assert!(connection.is_closed());
}
