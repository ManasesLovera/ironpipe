//! Tests for the chat completions and models client against local mock servers.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Test helpers.

mod support;

use std::time::Duration;

use ironpipe_ai::{AiClient, AiError, ChatRequest, PromptMessage, ResponseFormat};
use ironpipe_core::{CancellationToken, NodeError};
use serde_json::{Value, json};
use support::RawServer;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_partial_json, header, method, path},
};

const API_KEY: &str = "sk-test-secret-123";

fn plain_request() -> ChatRequest {
    let mut request = ChatRequest::new(
        "test-model",
        vec![
            PromptMessage::system("Be brief."),
            PromptMessage::user("Hello"),
        ],
    );
    request.temperature = Some(0.2);
    request.max_output_tokens = Some(64);
    request
}

fn client(base_url: &str, key: Option<&str>) -> AiClient {
    AiClient::new(base_url, key, reqwest::Client::new()).expect("valid client")
}

fn sse(events: &[&str]) -> String {
    events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect()
}

#[tokio::test]
async fn non_streaming_chat_returns_text_model_finish_reason_and_usage() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", format!("Bearer {API_KEY}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model": "test-model-2026",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "Hello there!" },
                "finish_reason": "stop"
            }],
            "usage": {
                "prompt_tokens": 10,
                "completion_tokens": 4,
                "total_tokens": 14
            }
        })))
        .mount(&server)
        .await;

    let client = client(&format!("{}/v1", server.uri()), Some(API_KEY));
    let response = client.chat(&plain_request()).await.expect("chat succeeds");
    assert_eq!(response.text, "Hello there!");
    assert_eq!(response.model, "test-model-2026");
    assert_eq!(response.finish_reason.as_deref(), Some("stop"));
    let usage = response.usage.expect("usage present");
    assert_eq!(
        (
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.total_tokens
        ),
        (Some(10), Some(4), Some(14))
    );

    let requests = server.received_requests().await.expect("requests recorded");
    assert_eq!(requests.len(), 1);
    let body: Value = requests[0].body_json().expect("json body");
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["stream"], false);
    assert_eq!(body["temperature"], 0.2);
    assert_eq!(body["max_tokens"], 64);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "Be brief.");
    assert_eq!(body["messages"][1]["role"], "user");
    assert_eq!(body["messages"][1]["content"], "Hello");
    assert!(body.get("response_format").is_none());
}

#[tokio::test]
async fn list_models_parses_ids_and_sends_no_key_when_absent() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "llama3.2" }, { "id": "qwen2.5" }]
        })))
        .mount(&server)
        .await;

    let cred = support::credential(&format!("{}/v1", server.uri()), None);
    let models = ironpipe_ai::list_models(&cred, reqwest::Client::new())
        .await
        .expect("models listed");
    assert_eq!(models, vec!["llama3.2", "qwen2.5"]);
    let requests = server.received_requests().await.expect("requests recorded");
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].headers.contains_key("authorization"));
}

#[tokio::test]
async fn wrong_key_is_non_retryable_and_never_leaks_the_key() {
    let server = MockServer::start().await;
    let echoed = format!("Incorrect API key provided: {} - check the key.", API_KEY);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "error": { "message": echoed, "type": "invalid_request_error" }
        })))
        .mount(&server)
        .await;

    let client = client(&format!("{}/v1", server.uri()), Some(API_KEY));
    let error = client.chat(&plain_request()).await.expect_err("401 fails");
    assert!(matches!(
        error,
        AiError::Provider {
            status: 401,
            retry_after: None,
            ..
        }
    ));
    let rendered = error.to_string();
    assert!(
        !rendered.contains(API_KEY),
        "error leaked the key: {rendered}"
    );
    assert!(rendered.contains("[redacted]"));
    assert!(!rendered.to_ascii_lowercase().contains("bearer"));
    assert!(rendered.contains("Check the API key"));

    let node = NodeError::from(error);
    assert_eq!(node.code, "ai_auth");
    assert!(!node.retryable);
    assert!(!node.message.contains(API_KEY));
}

#[tokio::test]
async fn provider_error_messages_are_limited_in_length() {
    let server = MockServer::start().await;
    let long = format!("{} {}", "x".repeat(2_000), API_KEY);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({
            "error": { "message": long }
        })))
        .mount(&server)
        .await;

    let client = client(&format!("{}/v1", server.uri()), Some(API_KEY));
    let error = client.chat(&plain_request()).await.expect_err("500 fails");
    let AiError::Provider { message, .. } = &error else {
        panic!("unexpected error: {error:?}");
    };
    assert!(message.chars().count() <= 500);
    assert!(!message.contains(API_KEY));
    let node = NodeError::from(error);
    assert_eq!(node.code, "ai_unavailable");
    assert!(node.retryable);
}

#[tokio::test]
async fn rate_limits_are_retryable_and_keep_retry_after() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "7")
                .set_body_json(json!({
                    "error": { "message": "Rate limit reached for requests." }
                })),
        )
        .mount(&server)
        .await;

    let client = client(&format!("{}/v1", server.uri()), Some(API_KEY));
    let error = client.chat(&plain_request()).await.expect_err("429 fails");
    assert!(matches!(
        error,
        AiError::Provider {
            status: 429,
            retry_after: Some(wait),
            ..
        } if wait == Duration::from_secs(7)
    ));
    let node = NodeError::from(error);
    assert_eq!(node.code, "ai_rate_limited");
    assert!(node.retryable);
    assert_eq!(node.retry_after, Some(Duration::from_secs(7)));
    assert!(node.message.contains("Rate limit reached"));
}

#[tokio::test]
async fn streaming_uses_stream_options_and_accepts_a_usage_chunk_without_choices() {
    let server = MockServer::start().await;
    let body = sse(&[
        r#"{"model":"m1","choices":[{"delta":{"content":"Hello"}}]}"#,
        r#"{"model":"m1","choices":[{"delta":{"content":" world"},"finish_reason":"stop"}]}"#,
        r#"{"model":"m1","choices":[],"usage":{"prompt_tokens":2,"completion_tokens":3,"total_tokens":5}}"#,
    ]);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(
            json!({"stream": true, "stream_options": {"include_usage": true}}),
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(&server)
        .await;

    let client = client(&format!("{}/v1", server.uri()), Some(API_KEY));
    let mut pieces = Vec::new();
    let response = client
        .chat_stream(&plain_request(), &mut |piece| pieces.push(piece.to_owned()))
        .await
        .expect("stream succeeds");
    assert_eq!(response.text, "Hello world");
    assert_eq!(pieces.concat(), "Hello world");
    assert_eq!(response.model, "m1");
    assert_eq!(response.finish_reason.as_deref(), Some("stop"));
    let usage = response.usage.expect("usage present");
    assert_eq!(usage.total_tokens, Some(5));
}

#[tokio::test]
async fn streaming_accepts_a_final_usage_chunk_that_omits_choices() {
    let server = MockServer::start().await;
    let body = sse(&[
        r#"{"choices":[{"delta":{"content":"ok"}}]}"#,
        r#"{"model":"m2","usage":{"total_tokens":9}}"#,
    ]);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(&server)
        .await;

    let client = client(&format!("{}/v1", server.uri()), None);
    let response = client
        .chat_stream(&plain_request(), &mut |_| {})
        .await
        .expect("stream succeeds without [DONE] or choices");
    assert_eq!(response.text, "ok");
    assert_eq!(response.model, "m2");
    assert_eq!(response.finish_reason, None);
    assert_eq!(response.usage.and_then(|usage| usage.total_tokens), Some(9));
}

#[tokio::test]
async fn streaming_handles_chunks_that_split_a_utf8_character_and_an_event() {
    let full = sse(&[
        r#"{"model":"m3","choices":[{"delta":{"content":"héllo 👍"}}]}"#,
        r#"{"model":"m3","choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        r#"{"model":"m3","choices":[],"usage":{"prompt_tokens":1,"completion_tokens":2,"total_tokens":3}}"#,
    ]);
    let bytes = full.as_bytes();
    let emoji = full.find('👍').expect("emoji present");
    let second = full
        .find(r#"{"model":"m3","choices":[{"delta":{}"#)
        .expect("second event");
    let mut splits = vec![emoji + 1, emoji + 3, second + 10]
        .into_iter()
        .filter(|index| *index > 0 && *index < bytes.len())
        .collect::<Vec<_>>();
    splits.sort_unstable();
    splits.dedup();
    let mut chunks = Vec::new();
    let mut start = 0;
    for split in splits {
        chunks.push(bytes[start..split].to_vec());
        start = split;
    }
    chunks.push(bytes[start..].to_vec());
    assert!(chunks.len() >= 4);

    let server = RawServer::streaming(chunks, false, Duration::from_millis(2)).await;
    let client = client(&server.base_url, None);
    let mut pieces = Vec::new();
    let response = client
        .chat_stream(&plain_request(), &mut |piece| pieces.push(piece.to_owned()))
        .await
        .expect("split stream succeeds without [DONE]");
    assert_eq!(response.text, "héllo 👍");
    assert_eq!(pieces.concat(), "héllo 👍");
    assert_eq!(response.model, "m3");
    assert_eq!(response.finish_reason.as_deref(), Some("stop"));
    let usage = response.usage.expect("usage present");
    assert_eq!(
        (
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.total_tokens
        ),
        (Some(1), Some(2), Some(3))
    );
}

#[tokio::test]
async fn malformed_stream_chunks_return_protocol_errors() {
    let cases = [
        ("not json", "data: {not json}\n\n"),
        ("not an object", "data: []\n\n"),
        ("no choices", "data: {\"model\":\"m\"}\n\n"),
        (
            "non-text delta",
            "data: {\"choices\":[{\"delta\":{\"content\":5}}]}\n\n",
        ),
        ("empty stream", "data: [DONE]\n\n"),
        ("no data at all", ": keepalive\n\n"),
    ];
    for (name, body) in cases {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .mount(&server)
            .await;
        let client = client(&format!("{}/v1", server.uri()), None);
        let error = client
            .chat_stream(&plain_request(), &mut |_| {})
            .await
            .expect_err(name);
        assert!(
            matches!(error, AiError::Protocol(_)),
            "{name}: unexpected error {error:?}"
        );
        let node = NodeError::from(error);
        assert_eq!(node.code, "ai_bad_response", "{name}");
        assert!(!node.retryable, "{name}");
    }
}

#[tokio::test]
async fn in_stream_error_object_is_reported_without_leaking_the_key() {
    let server = MockServer::start().await;
    let body = sse(&[&format!(r#"{{"error":{{"message":"bad key {API_KEY}"}}}}"#)]);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(&server)
        .await;

    let client = client(&format!("{}/v1", server.uri()), Some(API_KEY));
    let error = client
        .chat_stream(&plain_request(), &mut |_| {})
        .await
        .expect_err("error event fails");
    let message = error.to_string();
    assert!(message.contains("reported an error"));
    assert!(!message.contains(API_KEY));
    assert_eq!(NodeError::from(error).code, "ai_provider_error");
}

#[tokio::test]
async fn cancellation_during_a_stream_stops_and_reports_cancelled() {
    let first = sse(&[r#"{"model":"m","choices":[{"delta":{"content":"hi"}}]}"#]);
    let server = RawServer::streaming(vec![first.into_bytes()], true, Duration::ZERO).await;
    let cancel = CancellationToken::new();
    let client = client(&server.base_url, None).with_cancel(cancel.clone());
    let mut pieces = Vec::new();
    let error = client
        .chat_stream(&plain_request(), &mut |piece| {
            pieces.push(piece.to_owned());
            cancel.cancel();
        })
        .await
        .expect_err("cancelled stream fails");
    assert_eq!(pieces, vec!["hi"]);
    assert_eq!(error, AiError::Cancelled);
    let node = NodeError::from(error);
    assert_eq!(node.code, "cancelled");
    assert!(!node.retryable);
}

#[tokio::test]
async fn a_cancelled_token_sends_no_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(0)
        .mount(&server)
        .await;

    let cancel = CancellationToken::new();
    cancel.cancel();
    let client = client(&format!("{}/v1", server.uri()), None).with_cancel(cancel);
    let error = client.chat(&plain_request()).await.expect_err("cancelled");
    assert_eq!(error, AiError::Cancelled);
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
    server.verify().await;
}

#[tokio::test]
async fn timeouts_are_reported_for_streaming_and_plain_requests() {
    let streaming_server = RawServer::streaming(Vec::new(), true, Duration::ZERO).await;
    let stream_client =
        client(&streaming_server.base_url, None).with_timeout(Duration::from_millis(60));
    let error = stream_client
        .chat_stream(&plain_request(), &mut |_| {})
        .await
        .expect_err("stream times out");
    assert_eq!(error, AiError::Timeout);
    let node = NodeError::from(error);
    assert_eq!(node.code, "ai_timeout");
    assert!(node.retryable);

    let hanging = RawServer::hanging().await;
    let hang_client = client(&hanging.base_url, None).with_timeout(Duration::from_millis(60));
    let error = hang_client
        .chat(&plain_request())
        .await
        .expect_err("chat times out");
    assert_eq!(error, AiError::Timeout);
}

#[tokio::test]
async fn json_reply_to_a_stream_request_is_accepted() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model": "m",
            "choices": [{
                "message": { "role": "assistant", "content": "Whole reply" },
                "finish_reason": "stop"
            }]
        })))
        .mount(&server)
        .await;
    let client = client(&format!("{}/v1", server.uri()), None);
    let mut pieces = Vec::new();
    let response = client
        .chat_stream(&plain_request(), &mut |piece| pieces.push(piece.to_owned()))
        .await
        .expect("json reply accepted");
    assert_eq!(response.text, "Whole reply");
    assert_eq!(pieces, vec!["Whole reply"]);
}

#[tokio::test]
async fn structured_request_format_is_serialized_for_direct_callers() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{ "message": { "content": "{}" }, "finish_reason": "stop" }]
        })))
        .mount(&server)
        .await;
    let client = client(&format!("{}/v1", server.uri()), None);
    let mut request = plain_request();
    request.response_format = Some(ResponseFormat::JsonSchema {
        name: "response".into(),
        schema: json!({"type": "object"}),
        strict: true,
    });
    client.chat(&request).await.expect("chat succeeds");
    let requests = server.received_requests().await.expect("requests recorded");
    let body: Value = requests[0].body_json().expect("json body");
    assert_eq!(
        body["response_format"],
        json!({
            "type": "json_schema",
            "json_schema": {
                "name": "response",
                "schema": { "type": "object" },
                "strict": true
            }
        })
    );
}

#[tokio::test]
async fn debug_output_redacts_the_key() {
    let client = client(
        "https://user:password@example.test/v1?token=secret",
        Some(API_KEY),
    );
    let debug = format!("{client:?}");
    assert!(!debug.contains(API_KEY), "{debug}");
    assert!(!debug.contains("password"), "{debug}");
    assert!(!debug.contains("secret"), "{debug}");
    assert!(debug.contains("[redacted]"), "{debug}");
}

#[tokio::test]
async fn invalid_base_urls_are_config_errors() {
    for base in ["", "file:///tmp/x", "not a url", "https://"] {
        let error = AiClient::new(base, None, reqwest::Client::new()).expect_err("invalid base");
        assert!(matches!(error, AiError::Config(_)), "{base:?}: {error:?}");
    }
}

#[tokio::test]
async fn tool_calls_are_joined_from_every_provider_shape() {
    let server = MockServer::start().await;
    let chunk = |calls: serde_json::Value| {
        format!(
            "data: {}\n\n",
            json!({ "choices": [{ "delta": { "tool_calls": calls } }] })
        )
    };
    let body = [
        // No index: a new ID starts a call, anything else continues the last one.
        chunk(json!([{ "id": "a", "function": { "name": "one", "arguments": "{" } }])),
        chunk(json!([{ "function": { "name": "one", "arguments": "}" } }])),
        // Object arguments and no ID.
        chunk(json!([{ "index": 7, "id": "b", "function": { "name": "two", "arguments": { "x": 1 } } }])),
        // The same index with another ID is another call.
        chunk(json!([{ "index": 7, "id": "c", "function": { "name": "three" } }])),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat();
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
        .mount(&server)
        .await;
    let client = AiClient::new(&server.uri(), None, reqwest::Client::new()).unwrap();

    let response = client
        .chat_stream(&plain_request(), &mut |_| {})
        .await
        .unwrap();

    let calls: Vec<_> = response
        .tool_calls
        .iter()
        .map(|c| (c.id.as_str(), c.name.as_str(), c.arguments.as_str()))
        .collect();
    assert_eq!(
        calls,
        [
            ("a", "one", "{}"),
            ("b", "two", r#"{"x":1}"#),
            ("c", "three", "")
        ]
    );
}

#[tokio::test]
async fn a_whole_reply_carries_tool_calls_and_a_nameless_call_is_an_error() {
    for (function, expected) in [
        (json!({ "name": "one", "arguments": "{}" }), true),
        (json!({ "arguments": "{}" }), false),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{
                    "finish_reason": "tool_calls",
                    "message": { "content": null, "tool_calls": [{ "function": function }] },
                }],
            })))
            .mount(&server)
            .await;
        let client = AiClient::new(&server.uri(), None, reqwest::Client::new()).unwrap();

        match client.chat(&plain_request()).await {
            Ok(response) => {
                assert!(expected);
                assert_eq!(response.finish_reason.as_deref(), Some("tool_calls"));
                assert!(response.tool_calls[0].id.starts_with("call_"));
            }
            Err(error) => {
                assert!(!expected);
                assert!(matches!(error, AiError::Protocol(_)));
            }
        }
    }
}
