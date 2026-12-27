//! Which messages are answered, how, and in which order.

use std::sync::atomic::Ordering;
use std::time::Duration;

use ironpipe_core::AgentRole;
use serde_json::json;

use crate::support::{CHAT, TestApp, model, say, until};

#[tokio::test]
async fn a_direct_text_is_answered_in_its_own_session() {
    let server = model(vec![say("Hi there.")]).await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, true).await;
    let connection = app.online(&channel).await;

    connection.text("1", CHAT, "hello").await;
    connection.text("2", "42@lid", "hello").await;

    let mut sent = until("two replies", async || {
        Some(connection.sent()).filter(|sent| sent.len() == 2)
    })
    .await;
    sent.sort();
    assert_eq!(
        sent,
        [
            (CHAT.to_owned(), "Hi there.".to_owned()),
            ("42@lid".to_owned(), "Hi there.".to_owned()),
        ]
    );
    let sessions = app.sessions(&channel).await;
    let keys: Vec<&str> = sessions.iter().map(|s| s.session_key.as_str()).collect();
    assert_eq!(keys, [format!("waweb:{CHAT}").as_str(), "waweb:42@lid"]);
    assert!(sessions.iter().all(|s| s.channel == "whatsapp_web"));
    app.stop().await;
}

#[tokio::test]
async fn everything_else_is_ignored() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, true).await;
    let connection = app.online(&channel).await;

    connection.message("1", CHAT, true, Some("mine")).await;
    connection.text("2", "1-2@g.us", "group").await;
    connection.text("3", "status@broadcast", "status").await;
    connection.text("4", "9@newsletter", "news").await;
    connection.message("5", CHAT, false, None).await;
    connection.text("6", CHAT, " \n ").await;
    connection.text("", CHAT, "no id").await;
    connection.text("7", CHAT, "real").await;
    // Redelivered.
    connection.text("7", CHAT, "real").await;
    connection.text("8", CHAT, "last").await;

    until("two replies", async || {
        (connection.sent().len() == 2).then_some(())
    })
    .await;
    let inputs: Vec<String> = app
        .messages(&channel)
        .await
        .into_iter()
        .filter(|m| m.role == AgentRole::User)
        .map(|m| m.content)
        .collect();
    assert_eq!(inputs, ["real", "last"]);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    app.stop().await;
}

#[tokio::test]
async fn one_chat_runs_one_turn_at_a_time_in_order() {
    let server = model(vec![
        say("first reply").set_delay(Duration::from_millis(300)),
        say("second reply"),
    ])
    .await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, true).await;
    let connection = app.online(&channel).await;

    connection.text("1", CHAT, "one").await;
    connection.text("2", CHAT, "two").await;

    until("two replies", async || {
        (connection.sent().len() == 2).then_some(())
    })
    .await;
    let replies: Vec<String> = connection.sent().into_iter().map(|(_, t)| t).collect();
    assert_eq!(replies, ["first reply", "second reply"]);
    let requests = server.received_requests().await.unwrap();
    let second = String::from_utf8_lossy(&requests[1].body).into_owned();
    assert!(second.contains("first reply"), "{second}");
    app.stop().await;
}

#[tokio::test]
async fn a_long_reply_is_split_and_a_failed_send_is_stored() {
    let first = "a".repeat(3_000);
    let second = "b".repeat(3_000);
    let server = model(vec![say(&format!("{first}\n\n{second}")), say("short")]).await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, true).await;
    let connection = app.online(&channel).await;

    connection.text("1", CHAT, "long please").await;
    let sent = until("two chunks", async || {
        Some(connection.sent()).filter(|sent| sent.len() == 2)
    })
    .await;
    assert_eq!(sent[0].1, first);
    assert_eq!(sent[1].1, second);

    connection.fail_send.store(true, Ordering::SeqCst);
    connection.text("2", CHAT, "again").await;
    let error = until("the stored error", async || {
        app.messages(&channel)
            .await
            .into_iter()
            .find(|m| m.content == "short")
            .and_then(|m| m.error)
    })
    .await;
    assert_eq!(error, "The reply could not be sent.");
    app.stop().await;
}

#[tokio::test]
async fn disabling_cancels_the_running_turn() {
    let server = model(vec![say("late").set_delay(Duration::from_secs(60))]).await;
    let mut app = TestApp::new().await;
    let channel = app.channel("Desk", &server, true).await;
    let connection = app.online(&channel).await;
    connection.text("1", CHAT, "hello").await;
    connection.text("2", CHAT, "queued").await;
    until("the model call", async || {
        (!server.received_requests().await.unwrap().is_empty()).then_some(())
    })
    .await;

    let mut agent = channel.agent.clone();
    agent["channels"][0]["enabled"] = json!(false);
    app.save(&agent).await;

    until("the close", async || connection.is_closed().then_some(())).await;
    let messages = app.messages(&channel).await;
    assert_eq!(messages.len(), 2, "the queued message is dropped");
    assert!(messages[1].error.is_some());
    assert!(connection.sent().is_empty());
    app.stop().await;
}
