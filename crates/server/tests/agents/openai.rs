use axum::http::{Method, StatusCode, header};
use serde_json::{Value, json};
use wiremock::ResponseTemplate;

use crate::support::{Reply, TestApp, model, requests, say};

const CHAT: &str = "/v1/helper/chat/completions";
const MODELS: &str = "/v1/helper/models";

fn user(text: &str) -> Value {
    json!({ "messages": [{ "role": "user", "content": text }] })
}

fn assert_error(reply: &Reply, status: StatusCode, code: &str) {
    assert_eq!(reply.status, status, "{}", reply.text);
    assert_eq!(reply.json["error"]["code"], code, "{}", reply.text);
    assert!(reply.json["error"]["message"].is_string());
    assert!(reply.json["error"]["type"].is_string());
}

#[tokio::test]
async fn only_a_valid_bearer_token_is_accepted() {
    let app = TestApp::new().await;
    let server = model(vec![say("hi")]).await;
    app.ready_agent(&server).await;
    let wrong = vec![(header::AUTHORIZATION, "Bearer ip_wrong".to_owned())];
    // A signed-in browser's cookie is not enough.
    for headers in [Vec::new(), app.owner(), wrong] {
        for (method, path) in [(Method::GET, MODELS), (Method::POST, CHAT)] {
            let reply = app.send(method, path, &headers, Some(user("hi"))).await;
            assert_error(&reply, StatusCode::UNAUTHORIZED, "invalid_api_key");
        }
    }
    assert!(requests(&server).await.is_empty());
}

#[tokio::test]
async fn replies_have_the_openai_shapes() {
    let app = TestApp::new().await;
    let server = model(vec![say("Hello!")]).await;
    app.ready_agent(&server).await;
    let bearer = app.bearer().await;

    let models = app.send(Method::GET, MODELS, &bearer, None).await;
    assert_eq!(models.json["data"][0]["id"], "agent-helper");
    assert_eq!(models.json["data"][0]["owned_by"], "ironpipe");

    let whole = app
        .send(Method::POST, CHAT, &bearer, Some(user("hi")))
        .await;
    assert_eq!(whole.status, StatusCode::OK, "{}", whole.text);
    assert!(whole.json["id"].as_str().unwrap().starts_with("chatcmpl-"));
    assert_eq!(whole.json["object"], "chat.completion");
    assert_eq!(whole.json["model"], "test-model");
    assert_eq!(
        whole.json["choices"],
        json!([{ "index": 0, "finish_reason": "stop",
                 "message": { "role": "assistant", "content": "Hello!" } }])
    );
    assert_eq!(
        whole.json["usage"],
        json!({ "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 })
    );

    let mut body = user("again");
    body["stream"] = json!(true);
    let streamed = app.send(Method::POST, CHAT, &bearer, Some(body)).await;
    assert_eq!(streamed.headers[header::CONTENT_TYPE], "text/event-stream");
    assert!(
        streamed.text.ends_with("data: [DONE]\n\n"),
        "{}",
        streamed.text
    );
    let chunks = streamed.events();
    assert_eq!(chunks.len(), 2, "{}", streamed.text);
    assert_eq!(chunks[0]["object"], "chat.completion.chunk");
    assert_eq!(
        chunks[0]["choices"][0]["delta"],
        json!({ "content": "Hello!" })
    );
    assert_eq!(chunks[0]["choices"][0]["finish_reason"], Value::Null);
    assert_eq!(chunks[1]["choices"][0]["finish_reason"], "stop");
    assert_eq!(chunks[1]["usage"]["total_tokens"], 15);
    assert_eq!(chunks[0]["id"], chunks[1]["id"]);
}

#[tokio::test]
async fn messages_become_input_history_and_instructions() {
    let app = TestApp::new().await;
    let server = model(vec![say("ok")]).await;
    app.ready_agent(&server).await;
    let bearer = app.bearer().await;
    let send = async |body: Value| {
        let reply = app.send(Method::POST, CHAT, &bearer, Some(body)).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.text);
    };
    let mut first = user("remember me");
    first["user"] = json!("u1");
    send(first).await;
    let mut second = user("again");
    second["user"] = json!("u1");
    send(second).await;
    send(json!({ "user": "u1", "model": "ignored", "messages": [
        { "role": "system", "content": "Be brief." },
        { "role": "user", "content": "explicit" },
        { "role": "assistant", "content": "sure" },
        { "role": "user", "content": "now" },
    ] }))
    .await;

    let sent = requests(&server).await;
    assert_eq!(sent[0]["model"], "test-model");
    // One user message: the stored memory applies.
    assert!(sent[1].to_string().contains("remember me"));
    // Explicit history replaces it.
    let third = sent[2].to_string();
    assert!(!third.contains("remember me"), "{third}");
    assert!(third.contains("explicit") && third.contains("sure"));
    assert!(third.contains("Additional instructions from the API client:\\nBe brief."));
}

#[tokio::test]
async fn bad_requests_channels_and_provider_failures_are_openai_errors() {
    let app = TestApp::new().await;
    let server = model(vec![ResponseTemplate::new(400)]).await;
    let mut agent = app.ready_agent(&server).await;
    let bearer = app.bearer().await;
    for body in [
        json!({ "messages": [] }),
        json!({ "messages": [{ "role": "assistant", "content": "x" }] }),
        json!({ "messages": [{ "role": "tool", "content": "x" }] }),
        json!({ "messages": [{ "role": "user", "content": [] }] }),
        json!({ "messages": [{ "role": "user", "content": "x" }], "temperature": 1 }),
    ] {
        let reply = app.send(Method::POST, CHAT, &bearer, Some(body)).await;
        assert_error(&reply, StatusCode::BAD_REQUEST, "invalid_request");
    }
    let large = app
        .send(
            Method::POST,
            CHAT,
            &bearer,
            Some(user(&"a".repeat(1024 * 1024))),
        )
        .await;
    assert_error(&large, StatusCode::PAYLOAD_TOO_LARGE, "body_too_large");

    // A failure before any output has an HTTP status, streaming or not.
    for stream in [false, true] {
        let mut body = user("hi");
        body["stream"] = json!(stream);
        let reply = app.send(Method::POST, CHAT, &bearer, Some(body)).await;
        assert_error(&reply, StatusCode::BAD_GATEWAY, "model_error");
    }

    agent["channels"][0]["enabled"] = json!(false);
    app.save(&agent).await;
    for path in [MODELS, "/v1/nobody/models"] {
        let reply = app.send(Method::GET, path, &bearer, None).await;
        assert_error(&reply, StatusCode::NOT_FOUND, "model_not_found");
    }
}

#[tokio::test]
async fn each_token_may_send_sixty_requests_a_minute() {
    let app = TestApp::new().await;
    let server = model(vec![say("hi")]).await;
    app.ready_agent(&server).await;
    let (first, second) = (app.bearer().await, app.bearer().await);
    for _ in 0..60 {
        let reply = app.send(Method::GET, MODELS, &first, None).await;
        assert_eq!(reply.status, StatusCode::OK);
    }
    let limited = app.send(Method::GET, MODELS, &first, None).await;
    assert_error(
        &limited,
        StatusCode::TOO_MANY_REQUESTS,
        "rate_limit_exceeded",
    );
    assert_eq!(limited.headers[header::RETRY_AFTER], "60");
    let other = app.send(Method::GET, MODELS, &second, None).await;
    assert_eq!(other.status, StatusCode::OK);
    app.clock.advance(std::time::Duration::from_secs(60));
    let later = app.send(Method::GET, MODELS, &first, None).await;
    assert_eq!(later.status, StatusCode::OK);
}
