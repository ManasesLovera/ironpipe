//! Tests for structured output, native fallback, validation, and the single repair.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Test helpers.

mod support;

use ironpipe_ai::{AiClient, AiError, GenerateRequest, OutputFormat};
use ironpipe_core::NodeError;
use serde_json::{Value, json};
use support::credential;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_partial_json, method, path},
};

fn client(server: &MockServer) -> AiClient {
    let cred = credential(&format!("{}/v1", server.uri()), Some("sk-key"));
    AiClient::from_credential(&cred, reqwest::Client::new()).expect("client")
}

fn request(schema: Value) -> GenerateRequest {
    GenerateRequest {
        model: "test-model".into(),
        system: Some("Be precise.".into()),
        history: Vec::new(),
        message: "Give me an answer.".into(),
        temperature: Some(0.1),
        max_output_tokens: Some(100),
        output: OutputFormat::JsonSchema(schema),
    }
}

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": { "answer": { "type": "integer" } },
        "required": ["answer"],
        "additionalProperties": false
    })
}

fn reply(content: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "model": "test-model-2026",
        "choices": [{
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 5, "completion_tokens": 6, "total_tokens": 11 }
    }))
}

#[tokio::test]
async fn structured_output_sends_the_schema_and_returns_parsed_data() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply(r#"{"answer":42}"#))
        .mount(&server)
        .await;

    let result = client(&server)
        .generate(&request(schema()), &mut |_| {})
        .await
        .expect("structured output succeeds");
    assert_eq!(result.data, Some(json!({"answer": 42})));
    assert_eq!(result.text, r#"{"answer":42}"#);
    assert_eq!(result.model, "test-model-2026");
    assert_eq!(result.finish_reason.as_deref(), Some("stop"));
    assert_eq!(result.usage.and_then(|usage| usage.total_tokens), Some(11));

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 1);
    let body: Value = requests[0].body_json().expect("json");
    assert_eq!(body["response_format"]["json_schema"]["schema"], schema());
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(body["messages"][0]["role"], "system");
    let system = body["messages"][0]["content"]
        .as_str()
        .expect("system text");
    assert!(system.contains("Be precise."));
    assert!(system.contains("JSON Schema"));
    assert_eq!(body["messages"][1]["content"], "Give me an answer.");
}

#[tokio::test]
async fn fenced_json_is_accepted_as_structured_output() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply("```json\n{\"answer\": 7}\n```"))
        .mount(&server)
        .await;
    let result = client(&server)
        .generate(&request(schema()), &mut |_| {})
        .await
        .expect("fenced json accepted");
    assert_eq!(result.data, Some(json!({"answer": 7})));
}

#[tokio::test]
async fn unsupported_native_structured_output_falls_back_to_instructions_and_validation() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(
            json!({"response_format": {"type": "json_schema"}}),
        ))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": { "message": "response_format is not supported by this model" }
        })))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply(r#"{"answer": 3}"#))
        .mount(&server)
        .await;

    let result = client(&server)
        .generate(&request(schema()), &mut |_| {})
        .await
        .expect("fallback succeeds");
    assert_eq!(result.data, Some(json!({"answer": 3})));

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 2);
    let first: Value = requests[0].body_json().expect("json");
    let second: Value = requests[1].body_json().expect("json");
    assert!(first.get("response_format").is_some());
    assert!(second.get("response_format").is_none());
    let system = second["messages"][0]["content"].as_str().expect("system");
    assert!(system.contains("JSON Schema"));
    assert!(system.contains("answer"));
}

#[tokio::test]
async fn validation_failure_repairs_once_with_the_validation_problem() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply(r#"{"answer":"not a number"}"#))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply(r#"{"answer":9}"#))
        .mount(&server)
        .await;

    let result = client(&server)
        .generate(&request(schema()), &mut |_| {})
        .await
        .expect("repair succeeds");
    assert_eq!(result.data, Some(json!({"answer": 9})));

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 2);
    let repair: Value = requests[1].body_json().expect("json");
    let messages = repair["messages"].as_array().expect("messages");
    assert_eq!(messages[2]["role"], "assistant");
    assert_eq!(messages[2]["content"], r#"{"answer":"not a number"}"#);
    assert_eq!(messages[3]["role"], "user");
    let hint = messages[3]["content"].as_str().expect("repair prompt");
    assert!(hint.contains("did not match"));
    assert!(hint.contains("/answer"), "missing path in {hint:?}");
    assert!(hint.contains("integer"), "missing problem in {hint:?}");
}

#[tokio::test]
async fn a_second_invalid_reply_fails_with_the_problem_and_no_third_attempt() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply(r#"{"answer":"still wrong"}"#))
        .mount(&server)
        .await;

    let error = client(&server)
        .generate(&request(schema()), &mut |_| {})
        .await
        .expect_err("two invalid replies fail");
    let AiError::InvalidOutput { problems } = &error else {
        panic!("unexpected error: {error:?}");
    };
    let joined = problems.join(" ");
    assert!(joined.contains("/answer"), "{joined}");
    assert!(joined.contains("integer"), "{joined}");

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 2, "the repair attempt happens at most once");

    let node = NodeError::from(error.clone());
    assert_eq!(node.code, "ai_invalid_output");
    assert!(!node.retryable);
    assert!(node.message.contains("/answer"));
    let details = node.details.expect("details");
    assert_eq!(
        details["problems"].as_array().map(Vec::len),
        Some(problems.len())
    );
}

#[tokio::test]
async fn invalid_json_reply_is_repaired_once() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply("here you go: nope"))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply(r#"{"answer":1}"#))
        .mount(&server)
        .await;

    let result = client(&server)
        .generate(&request(schema()), &mut |_| {})
        .await
        .expect("repair succeeds");
    assert_eq!(result.data, Some(json!({"answer": 1})));
    let requests = server.received_requests().await.expect("requests");
    let repair: Value = requests[1].body_json().expect("json");
    let hint = repair["messages"][3]["content"].as_str().expect("hint");
    assert!(hint.contains("not valid JSON"), "{hint}");
}

#[tokio::test]
async fn fallback_provider_gets_at_most_one_repair_too() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(
            json!({"response_format": {"type": "json_schema"}}),
        ))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": { "message": "Unsupported field: response_format" }
        })))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(reply(r#"{"answer":"bad"}"#))
        .mount(&server)
        .await;

    let error = client(&server)
        .generate(&request(schema()), &mut |_| {})
        .await
        .expect_err("fallback still fails validation");
    assert!(matches!(error, AiError::InvalidOutput { .. }));
    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 3, "native, fallback, and one repair");
    for request in &requests[1..] {
        let body: Value = request.body_json().expect("json");
        assert!(body.get("response_format").is_none());
    }
}

#[tokio::test]
async fn remote_schema_references_fail_without_fetching_them() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(schema()))
        .expect(0)
        .mount(&server)
        .await;
    let schema_with_ref = json!({
        "type": "object",
        "properties": { "answer": { "$ref": format!("{}/schema.json", server.uri()) } }
    });
    let error = client(&server)
        .generate(&request(schema_with_ref), &mut |_| {})
        .await
        .expect_err("remote reference fails");
    assert!(
        matches!(error, AiError::InvalidSchema(_)),
        "unexpected error: {error:?}"
    );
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
async fn invalid_schema_fails_before_any_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let error = client(&server)
        .generate(&request(json!({"type": 5})), &mut |_| {})
        .await
        .expect_err("invalid schema fails");
    assert!(matches!(error, AiError::InvalidSchema(_)));
    assert_eq!(NodeError::from(error).code, "ai_invalid_schema");
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
}

#[tokio::test]
async fn auth_errors_are_not_treated_as_unsupported_structured_output() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "error": { "message": "Invalid API key" }
        })))
        .mount(&server)
        .await;
    let error = client(&server)
        .generate(&request(schema()), &mut |_| {})
        .await
        .expect_err("401 fails");
    assert!(matches!(error, AiError::Provider { status: 401, .. }));
    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 1);
}
