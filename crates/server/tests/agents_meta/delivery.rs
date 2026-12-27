//! Payloads, duplicates, ordering, replies, and send failures.

use std::{
    io,
    sync::{Arc, Mutex},
};

use axum::http::{StatusCode, header::AUTHORIZATION};
use ironpipe_core::AgentRole;
use serde_json::{Value, json};

use crate::support::{
    ACCESS_TOKEN, AI_KEY, APP_SECRET, INSTAGRAM, TestApp, VERIFY_TOKEN, WHATSAPP, ig_event,
    instagram, wa_text, whatsapp,
};

#[tokio::test]
async fn a_whatsapp_text_is_answered_and_everything_else_is_ignored() {
    let app = TestApp::new().await;
    let channel = app.channel(WHATSAPP, true).await;
    let mut statuses = whatsapp(json!([]));
    statuses["entry"][0]["changes"][0]["value"]["statuses"] =
        json!([{ "id": "s", "status": "read" }]);
    app.deliver(&channel, &statuses).await;
    let mut other_number = whatsapp(json!([wa_text("n", "1", "other number")]));
    other_number["entry"][0]["changes"][0]["value"]["metadata"]["phone_number_id"] = json!("999");
    app.deliver(&channel, &other_number).await;
    app.deliver(&channel, &json!({ "object": "page", "entry": [] }))
        .await;
    app.deliver(
        &channel,
        &instagram(json!([ig_event(
            "9",
            json!({ "mid": "x", "text": "wrong platform" })
        )])),
    )
    .await;
    app.deliver(
        &channel,
        &whatsapp(json!([
            { "from": "1", "id": "a", "type": "image", "image": { "id": "m" } },
            { "from": "1", "id": "b", "type": "reaction", "reaction": { "emoji": "+" } },
            { "id": "c", "from_user_id": "US.1", "type": "text", "text": { "body": "no number" } },
            wa_text("d", "15550000000", "from the business"),
            wa_text("e", "18095550100", "hello"),
        ])),
    )
    .await;

    let sends = app.sends(1).await;
    assert_eq!(
        sends,
        [json!({
            "messaging_product": "whatsapp", "recipient_type": "individual",
            "to": "18095550100", "type": "text", "text": { "body": "re: hello" },
        })]
    );
    let request = &app.graph.received_requests().await.unwrap()[0];
    assert_eq!(request.url.path(), "/100/messages");
    assert_eq!(
        request.headers[AUTHORIZATION.as_str()],
        format!("Bearer {ACCESS_TOKEN}").as_str()
    );
    assert_eq!(app.prompts().await.len(), 1);

    let sessions = app.sessions(&channel).await;
    let [(kind, key, messages)] = sessions.as_slice() else {
        panic!("{sessions:?}");
    };
    assert_eq!((kind.as_str(), key.as_str()), (WHATSAPP, "wa:18095550100"));
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].content, "re: hello");
    assert_eq!(messages[1].error, None);
}

#[tokio::test]
async fn an_instagram_text_is_answered_and_echoes_are_ignored() {
    let app = TestApp::new().await;
    let channel = app.channel(INSTAGRAM, true).await;
    let ignored = |id: &str, flag: &str| {
        let mut message = json!({ "mid": id, "text": "ignored" });
        message[flag] = json!(true);
        ig_event("9", message)
    };
    app.deliver(
        &channel,
        &instagram(json!([
            ignored("a", "is_echo"),
            ignored("b", "is_self"),
            ignored("c", "is_deleted"),
            ignored("d", "is_unsupported"),
            ig_event("9", json!({ "mid": "e", "attachments": [{ "type": "image" }] })),
            ig_event("200", json!({ "mid": "f", "text": "own account" })),
            { "sender": { "id": "9" }, "read": { "mid": "g" } },
            { "sender": { "id": "9" }, "reaction": { "mid": "h" } },
            ig_event("777", json!({ "mid": "i", "text": "hi" })),
        ])),
    )
    .await;

    let sends = app.sends(1).await;
    assert_eq!(
        sends,
        [json!({ "recipient": { "id": "777" }, "message": { "text": "re: hi" } })]
    );
    let request = &app.graph.received_requests().await.unwrap()[0];
    assert_eq!(request.url.path(), "/200/messages");
    assert_eq!(app.prompts().await.len(), 1);
    let sessions = app.sessions(&channel).await;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].0, INSTAGRAM);
    assert_eq!(sessions[0].1, "ig:777");
}

#[tokio::test]
async fn another_instagram_account_of_the_app_is_not_answered() {
    let app = TestApp::new().await;
    let channel = app.channel(INSTAGRAM, true).await;
    let mut payload = instagram(json!([ig_event(
        "7",
        json!({ "mid": "a", "text": "theirs" })
    )]));
    payload["entry"][0]["id"] = json!("201");
    let ours = instagram(json!([ig_event(
        "8",
        json!({ "mid": "b", "text": "ours" })
    )]));
    payload["entry"]
        .as_array_mut()
        .unwrap()
        .push(ours["entry"][0].clone());
    app.deliver(&channel, &payload).await;

    let sends = app.sends(1).await;
    assert_eq!(
        sends,
        [json!({ "recipient": { "id": "8" }, "message": { "text": "re: ours" } })]
    );
    assert_eq!(app.prompts().await.len(), 1);
    let sessions = app.sessions(&channel).await;
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(sessions[0].1, "ig:8");
}

#[tokio::test]
async fn a_repeated_delivery_runs_no_second_turn() {
    let app = TestApp::new().await;
    let channel = app.channel(WHATSAPP, true).await;
    let first = whatsapp(json!([
        wa_text("same", "1", "one"),
        wa_text("same", "1", "one")
    ]));
    app.deliver(&channel, &first).await;
    app.deliver(&channel, &first).await;
    // A later message of the session finishes after anything queued before it.
    app.deliver(&channel, &whatsapp(json!([wa_text("next", "1", "two")])))
        .await;
    let bodies: Vec<Value> = app
        .sends(2)
        .await
        .iter()
        .map(|send| send["text"]["body"].clone())
        .collect();
    assert_eq!(bodies, ["re: one", "re: two"]);
    assert_eq!(app.prompts().await.len(), 2);
}

#[tokio::test]
async fn one_session_runs_in_order_and_others_do_not_wait() {
    let app = TestApp::new().await;
    let channel = app.channel(WHATSAPP, true).await;
    app.deliver(
        &channel,
        &whatsapp(json!([wa_text("1", "1", "slow first")])),
    )
    .await;
    app.deliver(&channel, &whatsapp(json!([wa_text("2", "1", "second")])))
        .await;
    app.deliver(&channel, &whatsapp(json!([wa_text("3", "2", "elsewhere")])))
        .await;

    let bodies: Vec<Value> = app
        .sends(3)
        .await
        .iter()
        .map(|send| send["text"]["body"].clone())
        .collect();
    assert_eq!(bodies, ["re: elsewhere", "re: slow first", "re: second"]);
    // The second turn saw the whole first turn.
    let prompts = app.prompts().await;
    let second = prompts.last().unwrap()["messages"].to_string();
    assert!(second.contains("re: slow first"), "{second}");
}

#[tokio::test]
async fn a_long_reply_is_sent_in_order_in_chunks() {
    let app = TestApp::new().await;
    let channel = app.channel(INSTAGRAM, true).await;
    app.deliver(
        &channel,
        &instagram(json!([ig_event(
            "7",
            json!({ "mid": "1", "text": "long" })
        )])),
    )
    .await;
    let texts: Vec<String> = app
        .sends(2)
        .await
        .iter()
        .map(|send| send["message"]["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(texts, [format!("{}.", "a".repeat(900)), "b".repeat(900)]);
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn failures_are_stored_and_logged_without_secrets() {
    let log = Log::default();
    let writer = log.clone();
    // Global, so that no test running at the same time can hide a log line from it.
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish(),
    )
    .unwrap();
    let app = TestApp::with_graph_status(401).await;
    let channel = app.channel(WHATSAPP, true).await;
    let (status, _, text) = app
        .deliver_raw(&channel, b"{}".to_vec(), Some("sha256=00"))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A failing turn does not fail the delivery and sends nothing.
    app.deliver(&channel, &whatsapp(json!([wa_text("1", "1", "break")])))
        .await;
    // The long reply stops at its first failed chunk.
    app.deliver(&channel, &whatsapp(json!([wa_text("2", "1", "long")])))
        .await;
    app.deliver(&channel, &whatsapp(json!([wa_text("3", "1", "last")])))
        .await;
    let sends = app.sends(2).await;
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[1]["text"]["body"], "re: last");

    let mut errors = Vec::new();
    for _ in 0..500 {
        errors = app.sessions(&channel).await[0]
            .2
            .iter()
            .filter(|message| message.role == AgentRole::Assistant)
            .map(|message| message.error.clone().unwrap_or_default())
            .collect();
        if errors.last().is_some_and(|error| !error.is_empty()) && errors.len() == 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(errors[1], "The reply could not be sent.");
    assert_eq!(errors[2], "The reply could not be sent.");

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("a reply could not be sent"), "{log}");
    let stored = format!("{:?}", app.sessions(&channel).await);
    for secret in [ACCESS_TOKEN, APP_SECRET, VERIFY_TOKEN, AI_KEY] {
        for (place, haystack) in [("log", &log), ("messages", &stored), ("response", &text)] {
            assert!(!haystack.contains(secret), "{secret} in the {place}");
        }
    }
}
