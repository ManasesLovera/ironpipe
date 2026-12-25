//! Integration tests for the public chat pages, streaming, sessions, and widget.

use std::time::Duration;

use axum::http::{Method, StatusCode, header::HeaderName};
use ironpipe_core::{
    NodeSpec, RunStatus, Workflow,
    store::{ChatMessage, ChatRole, ChatStore, RunStore, TriggerKind},
    testkit::WorkflowBuilder,
};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use crate::support::{HeldServer, TestApp, run_ids, sse_events};

fn chat_params(path: &str, welcome: &str) -> Value {
    json!({
        "path": path,
        "welcome_message": welcome,
        "access": "public",
        "password_credential": "",
        "allowed_origins": ""
    })
}

fn chat_workflow(params: Value, reply: Option<&str>) -> Workflow {
    let mut builder = WorkflowBuilder::new("Chat bot")
        .spec(NodeSpec::new("chat", "trigger.chat").with_params(params));
    if let Some(value) = reply {
        builder = builder
            .spec(NodeSpec::new("reply", "logic.set").with_params(json!({
                "mode": "add_replace",
                "fields": [{ "path": "text", "type": "string", "value": value }]
            })))
            .edge("chat", "reply");
    }
    builder.build()
}

async fn publish_chat(
    app: &TestApp,
    params: Value,
    reply: Option<&str>,
) -> ironpipe_core::WorkflowId {
    let path = params["path"].as_str().unwrap().to_owned();
    app.publish_one(
        chat_workflow(params, reply),
        "chat",
        TriggerKind::Chat,
        &path,
    )
    .await
}

async fn open_chat(app: &TestApp, path: &str) -> (crate::support::TestResponse, String) {
    let response = app.get(&format!("/chat/{path}")).await;
    let pair = response
        .cookie_pair("ironpipe_chat_s_")
        .expect("chat session cookie");
    (response, pair)
}

async fn send_message(
    app: &TestApp,
    path: &str,
    cookie: &str,
    message: &str,
) -> crate::support::TestResponse {
    app.call(Method::POST, &format!("/chat/{path}/message"))
        .cookie_pair(cookie)
        .json(json!({ "message": message }))
        .send()
        .await
}

async fn collect_events(
    app: &TestApp,
    path: &str,
    cookie: &str,
    run_id: &str,
) -> crate::support::TestResponse {
    tokio::time::timeout(
        Duration::from_secs(10),
        app.call(Method::GET, &format!("/chat/{path}/events?run={run_id}"))
            .cookie_pair(cookie)
            .send(),
    )
    .await
    .expect("chat events finished")
}

async fn create_credential(
    app: &TestApp,
    owner_cookie: &str,
    name: &str,
    kind: &str,
    data: Value,
) -> String {
    let response = app
        .call(Method::POST, "/api/credentials")
        .session(owner_cookie)
        .json(json!({ "name": name, "type": kind, "data": data }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text);
    response.json["id"].as_str().unwrap().to_owned()
}

fn cookie_value(pair: &str) -> &str {
    pair.split_once('=').map(|(_, value)| value).unwrap_or("")
}

#[tokio::test]
async fn chat_page_history_escaping_sessions_and_new_conversation() {
    let app = TestApp::new().await;
    let welcome = "Welcome <script>alert('welcome')</script> and <img src=x onerror=alert(1)>";
    let workflow_id = publish_chat(
        &app,
        chat_params("support", welcome),
        Some("Echo: {{ $json.message }}"),
    )
    .await;

    let (page, session_a) = open_chat(&app, "support").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text);
    let csp = page
        .header(HeaderName::from_static("content-security-policy"))
        .unwrap();
    assert!(csp.contains("default-src 'none'"), "{csp}");
    assert!(csp.contains("script-src 'self'"), "{csp}");
    assert!(!csp.contains("script-src 'self' 'unsafe-inline'"), "{csp}");
    assert!(csp.contains("frame-ancestors 'self'"), "{csp}");
    assert!(csp.contains("connect-src 'self'"), "{csp}");
    assert_eq!(
        page.header(HeaderName::from_static("cache-control"))
            .as_deref(),
        Some("no-store")
    );
    let session_cookie = page
        .raw_set_cookies()
        .into_iter()
        .find(|cookie| cookie.starts_with("ironpipe_chat_s_"))
        .unwrap();
    let text = page.text;
    assert!(text.contains("Welcome &lt;script&gt;alert(&#39;welcome&#39;)&lt;/script&gt;"));
    assert!(!text.contains("<script>alert"));
    assert!(!text.contains("<img src=x"));
    assert!(text.contains("<script src=\"/chat/support/chat.js\" defer></script>"));
    assert!(text.contains("id=\"chat\" class=\"card\" data-base=\"/chat/support\""));
    assert!(text.contains("<label for=\"chat-message\">Message</label>"));
    assert!(text.contains("<textarea id=\"chat-message\" name=\"message\""));
    assert!(text.contains("id=\"chat-new\""));
    assert!(text.contains("id=\"chat-status\""));
    assert!(text.contains("role=\"log\""));
    assert!(text.contains("role=\"status\""));
    assert!(text.contains("<html lang=\"en\">"));
    assert!(text.contains("name=\"viewport\""));
    assert!(text.contains("@media (max-width: 480px)"));
    assert!(text.contains("prefers-reduced-motion"));
    assert!(!text.contains("onclick="));
    assert!(session_a.starts_with("ironpipe_chat_s_"));
    assert!(session_cookie.contains("HttpOnly"));
    assert!(session_cookie.contains("SameSite=Lax"));
    assert!(session_cookie.contains("Path=/chat/support"));

    let sent = send_message(&app, "support", &session_a, "<script>alert('msg')</script>").await;
    assert_eq!(sent.status, StatusCode::ACCEPTED, "{}", sent.text);
    let run_id = sent.json["run_id"].as_str().unwrap().to_owned();
    let events = collect_events(&app, "support", &session_a, &run_id).await;
    assert_eq!(events.status, StatusCode::OK, "{}", events.text);
    assert!(
        events
            .header(HeaderName::from_static("content-type"))
            .unwrap_or_default()
            .starts_with("text/event-stream")
    );
    assert!(
        !events.text.contains("<script>alert('msg')"),
        "{}",
        events.text
    );
    let frames = sse_events(&events.text);
    let done = frames
        .iter()
        .find(|(name, _)| name == "done")
        .expect("done event");
    assert_eq!(done.1["text"], json!("Echo: <script>alert('msg')</script>"));
    assert_eq!(done.1["error"], json!(null));

    let history = app
        .call(Method::GET, "/chat/support")
        .cookie_pair(&session_a)
        .send()
        .await;
    assert_eq!(history.status, StatusCode::OK);
    assert!(
        history
            .text
            .contains("&lt;script&gt;alert(&#39;msg&#39;)&lt;/script&gt;")
    );
    assert!(
        history
            .text
            .contains("Echo: &lt;script&gt;alert(&#39;msg&#39;)&lt;/script&gt;")
    );
    assert!(!history.text.contains("<script>alert"));
    // Refreshing the page shows the same history without starting another run.
    let refreshed = app
        .call(Method::GET, "/chat/support")
        .cookie_pair(&session_a)
        .send()
        .await;
    assert_eq!(refreshed.status, StatusCode::OK);
    assert!(
        refreshed
            .text
            .contains("&lt;script&gt;alert(&#39;msg&#39;)&lt;/script&gt;")
    );
    assert_eq!(run_ids(&app, workflow_id).await.len(), 1);

    // A different visitor gets a fresh session and cannot read the first one.
    let (other_page, session_b) = open_chat(&app, "support").await;
    assert_ne!(session_a, session_b);
    assert!(!other_page.text.contains("msg"));
    assert!(!other_page.text.contains("Echo:"));
    let denied_events = app
        .call(Method::GET, &format!("/chat/support/events?run={run_id}"))
        .cookie_pair(&session_b)
        .send()
        .await;
    assert_eq!(denied_events.status, StatusCode::NOT_FOUND);
    assert_eq!(denied_events.error_code(), "no_message");

    // A new conversation rotates the session cookie and clears the transcript.
    let new_chat = app
        .call(Method::POST, "/chat/support/new")
        .cookie_pair(&session_a)
        .send()
        .await;
    assert_eq!(new_chat.status, StatusCode::NO_CONTENT);
    let session_c = new_chat
        .cookie_pair("ironpipe_chat_s_")
        .expect("rotated session cookie");
    assert_ne!(cookie_value(&session_a), cookie_value(&session_c));
    let fresh = app
        .call(Method::GET, "/chat/support")
        .cookie_pair(&session_c)
        .send()
        .await;
    assert!(!fresh.text.contains("Echo:"));
    assert!(!fresh.text.contains("&#39;msg&#39;"));
}

#[tokio::test]
async fn chat_streams_ai_text_and_saves_each_turn_once() {
    let app = TestApp::new().await;
    let mock = MockServer::start().await;
    let first = json!({
        "model": "m-from-mock",
        "choices": [{ "delta": { "content": "Hello " } }]
    });
    let second = json!({
        "model": "m-from-mock",
        "choices": [{ "delta": { "content": "<script>world</script>" } }]
    });
    let finish = json!({
        "model": "m-from-mock",
        "choices": [{ "delta": {}, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3 }
    });
    let body = format!("data: {first}\n\ndata: {second}\n\ndata: {finish}\n\n");
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(&mock)
        .await;

    let owner = app.setup().await;
    let credential = create_credential(
        &app,
        &owner,
        "AI",
        "ai",
        json!({ "base_url": format!("{}/v1", mock.uri()), "api_key": "sk-test" }),
    )
    .await;
    let workflow = WorkflowBuilder::new("AI chat")
        .spec(NodeSpec::new("chat", "trigger.chat").with_params(chat_params("ai", "")))
        .spec(NodeSpec::new("ai", "ai.generate").with_params(json!({
            "credential": credential,
            "model": "test-model",
            "message": "{{ $json.message }}",
            "memory": true,
            "memory_session": "{{ $json.session }}",
            "memory_limit": 20,
            "output_format": "text"
        })))
        .edge("chat", "ai")
        .build();
    let workflow_id = app
        .publish_one(workflow, "chat", TriggerKind::Chat, "ai")
        .await;

    let (_page, session) = open_chat(&app, "ai").await;
    let sent = send_message(&app, "ai", &session, "Hi").await;
    assert_eq!(sent.status, StatusCode::ACCEPTED, "{}", sent.text);
    let run_id = sent.json["run_id"].as_str().unwrap().to_owned();
    let events = collect_events(&app, "ai", &session, &run_id).await;
    assert_eq!(events.status, StatusCode::OK);
    assert!(!events.text.contains("<script>world"), "{}", events.text);
    let frames = sse_events(&events.text);
    let chunk = frames
        .iter()
        .find(|(name, _)| name == "chunk")
        .expect("streamed chunk");
    assert!(
        chunk.1["text"].as_str().unwrap().contains("Hello"),
        "{:?}",
        chunk
    );
    let done = frames
        .iter()
        .find(|(name, _)| name == "done")
        .expect("done");
    assert_eq!(done.1["text"], json!("Hello <script>world</script>"));

    // The AI step memory appended the pair; the chat server must not append it again.
    let session_id = cookie_value(&session).to_owned();
    let stored = app
        .store
        .last_messages(workflow_id, &session_id, 10)
        .await
        .unwrap();
    let summary: Vec<(ChatRole, &str)> = stored
        .iter()
        .map(|message| (message.role, message.content.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (ChatRole::User, "Hi"),
            (ChatRole::Assistant, "Hello <script>world</script>")
        ]
    );
    let page = app
        .call(Method::GET, "/chat/ai")
        .cookie_pair(&session)
        .send()
        .await;
    assert_eq!(
        page.text
            .matches("Hello &lt;script&gt;world&lt;/script&gt;")
            .count(),
        1
    );
    assert!(!page.text.contains("<script>world"));

    // A second turn sees the first once in memory and still saves one pair.
    let sent = send_message(&app, "ai", &session, "Again").await;
    assert_eq!(sent.status, StatusCode::ACCEPTED, "{}", sent.text);
    let run_id = sent.json["run_id"].as_str().unwrap().to_owned();
    let events = collect_events(&app, "ai", &session, &run_id).await;
    let done = sse_events(&events.text)
        .into_iter()
        .find(|(name, _)| name == "done")
        .unwrap();
    assert_eq!(done.1["text"], json!("Hello <script>world</script>"));
    let stored = app
        .store
        .last_messages(workflow_id, &session_id, 10)
        .await
        .unwrap();
    assert_eq!(stored.len(), 4);
    let requests = mock.received_requests().await.unwrap();
    let second: Value = requests[1].body_json().unwrap();
    let contents: Vec<&str> = second["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["content"].as_str().unwrap())
        .collect();
    assert_eq!(
        contents,
        vec!["Hi", "Hello <script>world</script>", "Again"]
    );
}

#[tokio::test]
async fn chat_allows_one_message_per_session_and_recovers_after_errors() {
    let app = TestApp::new().await;
    let mut held = HeldServer::start().await;
    let workflow = WorkflowBuilder::new("Held chat")
        .spec(NodeSpec::new("chat", "trigger.chat").with_params(chat_params("held", "")))
        .spec(NodeSpec::new("call", "action.http").with_params(json!({
            "method": "GET",
            "url": held.url
        })))
        .edge("chat", "call")
        .build();
    let _held_workflow = app
        .publish_one(workflow, "chat", TriggerKind::Chat, "held")
        .await;
    let (_page, session) = open_chat(&app, "held").await;
    let first = send_message(&app, "held", &session, "hold on").await;
    assert_eq!(first.status, StatusCode::ACCEPTED, "{}", first.text);
    held.wait_started().await;
    let busy = send_message(&app, "held", &session, "second").await;
    assert_eq!(busy.status, StatusCode::CONFLICT, "{}", busy.text);
    assert_eq!(busy.error_code(), "busy");
    assert!(
        busy.json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Wait")
    );
    held.release();
    let run_id = first.json["run_id"].as_str().unwrap().to_owned();
    let events = collect_events(&app, "held", &session, &run_id).await;
    assert_eq!(events.status, StatusCode::OK, "{}", events.text);
    assert!(
        sse_events(&events.text)
            .iter()
            .any(|(name, _)| name == "done")
    );

    let failing = WorkflowBuilder::new("Failing chat")
        .spec(NodeSpec::new("chat", "trigger.chat").with_params(chat_params("fail", "")))
        .spec(NodeSpec::new("stop", "logic.stop").with_params(json!({
            "message": "internal boom",
            "code": "stopped"
        })))
        .edge("chat", "stop")
        .build();
    let failing_id = app
        .publish_one(failing, "chat", TriggerKind::Chat, "fail")
        .await;
    let (_page, session) = open_chat(&app, "fail").await;
    let sent = send_message(&app, "fail", &session, "hello").await;
    assert_eq!(sent.status, StatusCode::ACCEPTED, "{}", sent.text);
    let run_id = sent.json["run_id"].as_str().unwrap().to_owned();
    let events = collect_events(&app, "fail", &session, &run_id).await;
    let done = sse_events(&events.text)
        .into_iter()
        .find(|(name, _)| name == "done")
        .unwrap();
    assert!(done.1["error"].is_string(), "{:?}", done);
    assert_eq!(
        done.1["error"],
        json!("The message could not be answered. Try again.")
    );
    assert!(!events.text.contains("internal boom"));
    let stored = app
        .store
        .load_run(run_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.run.status, RunStatus::Failed);
    // Failed turns are not saved, and the session is free for a retry.
    let session_id = cookie_value(&session).to_owned();
    let history = app
        .store
        .last_messages(failing_id, &session_id, 10)
        .await
        .unwrap();
    assert!(history.is_empty());
    let retry = send_message(&app, "fail", &session, "hello").await;
    assert_eq!(retry.status, StatusCode::ACCEPTED, "{}", retry.text);
    let run_id = retry.json["run_id"].as_str().unwrap().to_owned();
    let events = collect_events(&app, "fail", &session, &run_id).await;
    assert!(
        sse_events(&events.text)
            .iter()
            .any(|(name, _)| name == "done")
    );
}

#[tokio::test]
async fn chat_password_access_origins_and_rate_limits() {
    let app = TestApp::new().await;
    let owner = app.setup().await;
    let credential = create_credential(
        &app,
        &owner,
        "Chat password",
        "bearer",
        json!({ "token": "shared-secret-token" }),
    )
    .await;
    let mut params = chat_params("private", "Hi there");
    params["access"] = json!("password");
    params["password_credential"] = json!(credential);
    params["allowed_origins"] = json!("https://embed.example, http://localhost:3000, bad");
    publish_chat(&app, params, Some("Echo: {{ $json.message }}")).await;

    let page = app.get("/chat/private").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.text.contains("Enter the shared password"));
    assert!(page.text.contains("action=\"/chat/private/unlock\""));
    assert!(page.text.contains("id=\"chat-password\""));
    assert!(!page.text.contains("id=\"chat-message\""));
    assert!(!page.text.contains("shared-secret-token"));

    let wrong = app
        .call(Method::POST, "/chat/private/unlock")
        .form(&[("password", "wrong")])
        .send()
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert!(wrong.text.contains("That password is not correct."));
    assert!(wrong.cookie_pair("ironpipe_chat_a_").is_none());

    for _ in 0..4 {
        let wrong = app
            .call(Method::POST, "/chat/private/unlock")
            .form(&[("password", "wrong")])
            .send()
            .await;
        assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    }
    let limited = app
        .call(Method::POST, "/chat/private/unlock")
        .form(&[("password", "wrong")])
        .send()
        .await;
    assert_eq!(
        limited.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{}",
        limited.text
    );
    assert!(
        limited
            .header(HeaderName::from_static("retry-after"))
            .is_some()
    );
    app.clock.advance(Duration::from_secs(61));

    let unlock = app
        .call(Method::POST, "/chat/private/unlock")
        .form(&[("password", "shared-secret-token")])
        .send()
        .await;
    assert_eq!(unlock.status, StatusCode::SEE_OTHER, "{}", unlock.text);
    assert_eq!(unlock.location().as_deref(), Some("/chat/private"));
    let access_pair = unlock
        .cookie_pair("ironpipe_chat_a_")
        .expect("access cookie");
    assert!(access_pair.starts_with("ironpipe_chat_a_"));
    let access_raw = unlock
        .raw_set_cookies()
        .into_iter()
        .find(|cookie| cookie.starts_with("ironpipe_chat_a_"))
        .unwrap();
    assert!(access_raw.contains("HttpOnly"));
    assert!(access_raw.contains("SameSite=Lax"));

    let unlocked_page = app
        .call(Method::GET, "/chat/private")
        .cookie_pair(&access_pair)
        .send()
        .await;
    assert_eq!(unlocked_page.status, StatusCode::OK);
    let csp = unlocked_page
        .header(HeaderName::from_static("content-security-policy"))
        .unwrap();
    assert!(
        csp.contains("frame-ancestors 'self' https://embed.example http://localhost:3000"),
        "{csp}"
    );
    assert!(
        unlocked_page
            .header(HeaderName::from_static("x-frame-options"))
            .as_deref()
            .is_none_or(str::is_empty)
    );
    assert!(unlocked_page.text.contains("id=\"chat-message\""));
    let session = unlocked_page
        .cookie_pair("ironpipe_chat_s_")
        .expect("session cookie");
    let both = format!("{access_pair}; {session}");

    let no_access = app
        .call(Method::POST, "/chat/private/message")
        .cookie_pair(&session)
        .json(json!({ "message": "Hi" }))
        .send()
        .await;
    assert_eq!(no_access.status, StatusCode::UNAUTHORIZED);
    assert_eq!(no_access.error_code(), "password_required");

    let evil = app
        .call(Method::POST, "/chat/private/message")
        .cookie_pair(&both)
        .origin("http://evil.example")
        .json(json!({ "message": "Hi" }))
        .send()
        .await;
    assert_eq!(evil.status, StatusCode::FORBIDDEN, "{}", evil.text);
    assert_eq!(evil.error_code(), "origin_mismatch");

    let allowed_origin = app
        .call(Method::POST, "/chat/private/message")
        .cookie_pair(&both)
        .origin("https://embed.example")
        .json(json!({ "message": "Hi" }))
        .send()
        .await;
    assert_eq!(
        allowed_origin.status,
        StatusCode::ACCEPTED,
        "{}",
        allowed_origin.text
    );

    let embed = app.get("/chat/private/embed.js").await;
    assert_eq!(embed.status, StatusCode::OK);
    assert!(
        embed
            .header(HeaderName::from_static("content-type"))
            .unwrap()
            .contains("javascript")
    );
    assert!(embed.text.contains("\"https://embed.example\""));
    assert!(embed.text.contains("\"http://localhost:3000\""));
    assert!(embed.text.contains("\"/chat/\""));
    assert!(!embed.text.contains("bad"));

    let public_params = chat_params("public", "");
    publish_chat(&app, public_params, Some("ok")).await;
    let empty_embed = app.get("/chat/public/embed.js").await;
    assert_eq!(empty_embed.status, StatusCode::OK);
    assert!(empty_embed.text.contains("var allowed = [];"));
    let missing_embed = app.get("/chat/missing/embed.js").await;
    assert_eq!(missing_embed.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn chat_rate_limit_size_limit_and_honeypot() {
    let app = TestApp::new().await;
    let workflow_id = publish_chat(
        &app,
        chat_params("limits", ""),
        Some("Echo: {{ $json.message }}"),
    )
    .await;

    let huge = app
        .call(Method::POST, "/chat/limits/message")
        .json(json!({ "message": "x".repeat(20_000) }))
        .send()
        .await;
    assert_eq!(huge.status, StatusCode::PAYLOAD_TOO_LARGE);

    let too_long = app
        .call(Method::POST, "/chat/limits/message")
        .json(json!({ "message": "x".repeat(4_001) }))
        .send()
        .await;
    assert_eq!(too_long.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(too_long.error_code(), "validation_failed");
    assert_eq!(
        too_long.json["error"]["message"],
        json!("Use at most 4000 characters.")
    );

    let empty = app
        .call(Method::POST, "/chat/limits/message")
        .json(json!({ "message": "   " }))
        .send()
        .await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        empty.json["error"]["message"],
        json!("Type a message first.")
    );

    for _ in 0..20 {
        let spam = app
            .call(Method::POST, "/chat/limits/message")
            .json(json!({ "message": "buy now", "__ironpipe_hp": "http://spam.example" }))
            .send()
            .await;
        assert_eq!(spam.status, StatusCode::ACCEPTED, "{}", spam.text);
        assert_eq!(spam.json["run_id"], json!(null));
    }
    assert_eq!(run_ids(&app, workflow_id).await.len(), 0);
    let limited = app
        .call(Method::POST, "/chat/limits/message")
        .json(json!({ "message": "hello" }))
        .send()
        .await;
    assert_eq!(
        limited.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{}",
        limited.text
    );
    assert_eq!(limited.error_code(), "rate_limited");
    assert!(
        limited
            .header(HeaderName::from_static("retry-after"))
            .is_some()
    );

    app.clock.advance(Duration::from_secs(61));
    let reset = app
        .call(Method::POST, "/chat/limits/message")
        .json(json!({ "message": "hello", "__ironpipe_hp": "spam" }))
        .send()
        .await;
    assert_eq!(reset.status, StatusCode::ACCEPTED);
}

#[tokio::test]
async fn chat_form_fallback_redirects_and_keeps_history_without_resubmitting() {
    let app = TestApp::new().await;
    let workflow_id = publish_chat(
        &app,
        chat_params("fallback", "Start"),
        Some("Echo: {{ $json.message }}"),
    )
    .await;
    let (_page, session) = open_chat(&app, "fallback").await;

    let sent = app
        .call(Method::POST, "/chat/fallback/message")
        .cookie_pair(&session)
        .form(&[("message", "Hello <b>nojs</b>")])
        .send()
        .await;
    assert_eq!(sent.status, StatusCode::SEE_OTHER, "{}", sent.text);
    assert_eq!(sent.location().as_deref(), Some("/chat/fallback"));
    assert_eq!(run_ids(&app, workflow_id).await.len(), 1);

    let page = app
        .call(Method::GET, "/chat/fallback")
        .cookie_pair(&session)
        .send()
        .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.text.contains("Hello &lt;b&gt;nojs&lt;/b&gt;"));
    assert!(page.text.contains("Echo: Hello &lt;b&gt;nojs&lt;/b&gt;"));
    assert!(!page.text.contains("<b>nojs</b>"));
    let refreshed = app
        .call(Method::GET, "/chat/fallback")
        .cookie_pair(&session)
        .send()
        .await;
    assert_eq!(refreshed.status, StatusCode::OK);
    assert_eq!(run_ids(&app, workflow_id).await.len(), 1);

    let script = app.get("/chat/fallback/chat.js").await;
    assert_eq!(script.status, StatusCode::OK);
    assert!(script.text.contains("EventSource"));
    assert!(script.text.contains("Retry"));
    assert!(script.text.contains("chat-new"));
    assert!(script.text.contains("textContent"));
    assert!(!script.text.contains("innerHTML"));
    let missing_script = app.get("/chat/missing/chat.js").await;
    assert_eq!(missing_script.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn chat_nested_trigger_paths_serve_every_endpoint() {
    let app = TestApp::new().await;
    let workflow_id = publish_chat(
        &app,
        chat_params("team/support", "Nested welcome"),
        Some("Echo: {{ $json.message }}"),
    )
    .await;
    let page = app.get("/chat/team/support").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text);
    assert!(page.text.contains("Nested welcome"));
    assert!(page.text.contains("data-base=\"/chat/team/support\""));
    let session = page.cookie_pair("ironpipe_chat_s_").expect("session");
    assert!(page.text.contains("src=\"/chat/team/support/chat.js\""));

    let script = app.get("/chat/team/support/chat.js").await;
    assert_eq!(script.status, StatusCode::OK);
    assert!(script.text.contains("EventSource"));
    let embed = app.get("/chat/team/support/embed.js").await;
    assert_eq!(embed.status, StatusCode::OK);
    assert!(embed.text.contains("\"/chat/\""));

    let sent = send_message(&app, "team/support", &session, "Hi nested").await;
    assert_eq!(sent.status, StatusCode::ACCEPTED, "{}", sent.text);
    let run_id = sent.json["run_id"].as_str().unwrap().to_owned();
    let events = collect_events(&app, "team/support", &session, &run_id).await;
    assert_eq!(events.status, StatusCode::OK, "{}", events.text);
    let done = sse_events(&events.text)
        .into_iter()
        .find(|(name, _)| name == "done")
        .unwrap();
    assert_eq!(done.1["text"], json!("Echo: Hi nested"));
    assert_eq!(run_ids(&app, workflow_id).await.len(), 1);

    let new_chat = app
        .call(Method::POST, "/chat/team/support/new")
        .cookie_pair(&session)
        .send()
        .await;
    assert_eq!(new_chat.status, StatusCode::NO_CONTENT);
    assert!(new_chat.cookie_pair("ironpipe_chat_s_").is_some());
}

#[tokio::test]
async fn chat_embedded_cookies_switch_to_same_site_none_over_https() {
    let app = TestApp::with_overrides(ironpipe_server::ConfigOverrides {
        public_url: Some("https://ironpipe.example".to_owned()),
        ..Default::default()
    })
    .await;
    let mut params = chat_params("embed", "");
    params["allowed_origins"] = json!("https://embed.example");
    publish_chat(&app, params, Some("ok")).await;
    let (page, _session) = open_chat(&app, "embed").await;
    let session_raw = page
        .raw_set_cookies()
        .into_iter()
        .find(|cookie| cookie.starts_with("ironpipe_chat_s_"))
        .unwrap();
    assert!(session_raw.contains("SameSite=None"), "{session_raw}");
    assert!(session_raw.contains("Secure"), "{session_raw}");
    assert!(!session_raw.contains("SameSite=Lax"), "{session_raw}");
    let csp = page
        .header(HeaderName::from_static("content-security-policy"))
        .unwrap();
    assert!(
        csp.contains("frame-ancestors 'self' https://embed.example"),
        "{csp}"
    );
    assert!(
        page.header(HeaderName::from_static("x-frame-options"))
            .as_deref()
            .is_none_or(str::is_empty)
    );

    let public_params = chat_params("plain", "");
    publish_chat(&app, public_params, Some("ok")).await;
    let plain = app.get("/chat/plain").await;
    let plain_raw = plain
        .raw_set_cookies()
        .into_iter()
        .find(|cookie| cookie.starts_with("ironpipe_chat_s_"))
        .unwrap();
    assert!(plain_raw.contains("SameSite=Lax"), "{plain_raw}");
    assert!(plain_raw.contains("Secure"), "{plain_raw}");

    // The shared password cookie follows the same cross-site rule.
    let owner = app.setup().await;
    let credential = create_credential(
        &app,
        &owner,
        "Password",
        "bearer",
        json!({ "token": "cross-site-secret" }),
    )
    .await;
    let mut private = chat_params("private-embed", "");
    private["access"] = json!("password");
    private["password_credential"] = json!(credential);
    private["allowed_origins"] = json!("https://embed.example");
    publish_chat(&app, private, Some("ok")).await;
    let unlock = app
        .call(Method::POST, "/chat/private-embed/unlock")
        .form(&[("password", "cross-site-secret")])
        .send()
        .await;
    assert_eq!(unlock.status, StatusCode::SEE_OTHER, "{}", unlock.text);
    let access_raw = unlock
        .raw_set_cookies()
        .into_iter()
        .find(|cookie| cookie.starts_with("ironpipe_chat_a_"))
        .unwrap();
    assert!(access_raw.contains("SameSite=None"), "{access_raw}");
    assert!(access_raw.contains("Secure"), "{access_raw}");
}

#[tokio::test]
async fn chat_dedupe_handles_templated_memory_and_sessions_over_the_history_cap() {
    let app = TestApp::new().await;
    let mock = MockServer::start().await;
    let delta = json!({
        "model": "m-from-mock",
        "choices": [{ "delta": { "content": "Answer" } }]
    });
    let finish = json!({
        "model": "m-from-mock",
        "choices": [{ "delta": {}, "finish_reason": "stop" }]
    });
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {delta}\n\ndata: {finish}\n\n")),
        )
        .mount(&mock)
        .await;
    let owner = app.setup().await;
    let credential = create_credential(
        &app,
        &owner,
        "AI",
        "ai",
        json!({ "base_url": format!("{}/v1", mock.uri()), "api_key": "sk-test" }),
    )
    .await;
    let workflow = WorkflowBuilder::new("Templated AI chat")
        .spec(NodeSpec::new("chat", "trigger.chat").with_params(chat_params("templated", "")))
        .spec(NodeSpec::new("ai", "ai.generate").with_params(json!({
            "credential": credential,
            "model": "test-model",
            "message": "<user>: {{ $json.message }}",
            "memory": true,
            "memory_session": "{{ $json.session }}",
            "memory_limit": 20,
            "output_format": "text"
        })))
        .edge("chat", "ai")
        .build();
    let workflow_id = app
        .publish_one(workflow, "chat", TriggerKind::Chat, "templated")
        .await;

    let (_page, session) = open_chat(&app, "templated").await;
    let sent = send_message(&app, "templated", &session, "Hi").await;
    assert_eq!(sent.status, StatusCode::ACCEPTED, "{}", sent.text);
    let run_id = sent.json["run_id"].as_str().unwrap().to_owned();
    let events = collect_events(&app, "templated", &session, &run_id).await;
    assert!(
        sse_events(&events.text)
            .iter()
            .any(|(name, _)| name == "done")
    );
    let session_id = cookie_value(&session).to_owned();
    let stored = app
        .store
        .last_messages(workflow_id, &session_id, 10)
        .await
        .unwrap();
    let summary: Vec<(ChatRole, &str)> = stored
        .iter()
        .map(|message| (message.role, message.content.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (ChatRole::User, "<user>: Hi"),
            (ChatRole::Assistant, "Answer")
        ]
    );
    let page = app
        .call(Method::GET, "/chat/templated")
        .cookie_pair(&session)
        .send()
        .await;
    assert!(page.text.contains("&lt;user&gt;: Hi"));
    assert_eq!(page.text.matches("bubble user").count(), 1);

    // A session already holding more than the display history cap still saves one turn.
    let (_page, long_session) = open_chat(&app, "templated").await;
    let long_id = cookie_value(&long_session).to_owned();
    let now = chrono::Utc::now();
    let seed: Vec<ChatMessage> = (0..1005)
        .map(|index| ChatMessage {
            role: if index % 2 == 0 {
                ChatRole::User
            } else {
                ChatRole::Assistant
            },
            content: format!("old message {index}"),
            created_at: now,
        })
        .collect();
    app.store
        .append_messages(workflow_id, &long_id, seed)
        .await
        .unwrap();
    let sent = send_message(&app, "templated", &long_session, "Long").await;
    assert_eq!(sent.status, StatusCode::ACCEPTED, "{}", sent.text);
    let run_id = sent.json["run_id"].as_str().unwrap().to_owned();
    let events = collect_events(&app, "templated", &long_session, &run_id).await;
    assert!(
        sse_events(&events.text)
            .iter()
            .any(|(name, _)| name == "done")
    );
    let stored = app
        .store
        .last_messages(workflow_id, &long_id, 2000)
        .await
        .unwrap();
    assert_eq!(stored.len(), 1007);
    assert_eq!(stored[stored.len() - 2].content, "<user>: Long");
    assert_eq!(stored[stored.len() - 1].content, "Answer");
}
