//! Tests for the `ai.generate` step: descriptor, parameters, streaming, and memory.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Test helpers.

mod support;

use std::{sync::Arc, time::Duration};

use ironpipe_ai::register;
use ironpipe_core::{
    Credential, Item, MAIN_PORT, Node, NodeContext, NodeGroup, NodeOutcome, NodeRegistry, NodeSpec,
    PortMap, WorkflowId,
    store::{ChatMessage, ChatRole, ChatStore},
    testkit::{FakeContext, MemoryStore},
};
use serde_json::{Value, json};
use support::{RawServer, credential, item};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_partial_json, method, path},
};

const KEY: &str = "sk-step-secret";

fn ai_node() -> Arc<dyn Node> {
    let mut registry = NodeRegistry::new();
    register(&mut registry);
    registry
        .get("ai.generate", 1)
        .expect("ai.generate is registered")
}

fn input(items: Vec<Item>) -> PortMap {
    PortMap::from([(MAIN_PORT.to_owned(), items)])
}

fn base_params(credential: &Credential) -> Value {
    json!({
        "credential": credential.id.to_string(),
        "model": "test-model",
        "message": "Hello"
    })
}

fn sse_reply(text: &str) -> String {
    let delta = json!({
        "model": "m-from-mock",
        "choices": [{ "delta": { "content": text } }]
    });
    let finish = json!({
        "model": "m-from-mock",
        "choices": [{ "delta": {}, "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3 }
    });
    format!("data: {delta}\n\ndata: {finish}\n\n")
}

fn json_reply(content: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "model": "m-from-mock",
        "choices": [{
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3 }
    }))
}

async fn mount_stream(server: &MockServer, text: &str) {
    let body = sse_reply(text);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(server)
        .await;
}

fn build_context(
    node: &Arc<dyn Node>,
    spec: NodeSpec,
    cred: Credential,
    store: Arc<MemoryStore>,
    items: Vec<Item>,
) -> FakeContext {
    FakeContext::builder(spec)
        .descriptor(node.descriptor())
        .credential(cred)
        .chat_store(store)
        .items(items)
        .build()
}

fn output_items(outcome: NodeOutcome) -> Vec<Item> {
    let NodeOutcome::Output(mut ports) = outcome else {
        panic!("expected output");
    };
    ports.remove(MAIN_PORT).expect("main output")
}

#[test]
fn descriptor_matches_the_architecture_and_covers_parameters() {
    let node = ai_node();
    let descriptor = node.descriptor();
    assert_eq!(descriptor.node_type, "ai.generate");
    assert_eq!(descriptor.version, 1);
    assert_eq!(descriptor.group, NodeGroup::Ai);
    assert!(!descriptor.safe_to_repeat);
    assert_eq!(descriptor.inputs, vec!["main"]);
    assert_eq!(node.outputs(&json!({})), vec!["main"]);
    for key in [
        "credential",
        "model",
        "system_prompt",
        "message",
        "temperature",
        "max_output_tokens",
        "memory",
        "memory_session",
        "memory_limit",
        "output_format",
        "output_schema",
    ] {
        assert!(
            descriptor.params.iter().any(|field| field.key == key),
            "missing parameter {key}"
        );
    }

    let issues = node.validate(&json!({"output_format": "xml"}));
    assert!(issues.iter().any(|issue| issue.path == "output_format"));

    let issues = node.validate(&json!({
        "output_format": "json_schema",
        "output_schema": { "type": 5 }
    }));
    assert!(issues.iter().any(|issue| issue.path == "output_schema"));

    for (params, path) in [
        (json!({"memory_limit": 0}), "memory_limit"),
        (json!({"max_output_tokens": 0}), "max_output_tokens"),
        (json!({"memory": "yes"}), "memory"),
        (json!({"temperature": "hot"}), "temperature"),
    ] {
        let issues = node.validate(&params);
        assert!(
            issues.iter().any(|issue| issue.path == path),
            "no issue for {path}: {issues:?}"
        );
    }
    assert!(
        node.validate(&json!({
            "output_format": "json_schema",
            "output_schema": { "type": "object" }
        }))
        .is_empty()
    );
}

#[tokio::test]
async fn text_step_streams_and_outputs_text_model_finish_reason_and_usage() {
    let server = MockServer::start().await;
    mount_stream(&server, "Hello there").await;
    let node = ai_node();
    let cred = credential(&format!("{}/v1", server.uri()), Some(KEY));
    let mut params = base_params(&cred);
    params["system_prompt"] = json!("Be brief.");
    params["message"] = json!("Hello {{ $json.name }}");
    let spec = NodeSpec::new("ask", "ai.generate").with_params(params);
    let ctx = build_context(
        &node,
        spec,
        cred,
        Arc::default(),
        vec![item(json!({"name": "Ada"})), item(json!({"name": "Bob"}))],
    );
    let outcome = node
        .execute(
            &ctx,
            input(vec![
                item(json!({"name": "Ada"})),
                item(json!({"name": "Bob"})),
            ]),
        )
        .await
        .expect("step succeeds");
    let items = output_items(outcome);
    assert_eq!(items.len(), 2);
    let first = &items[0].json;
    assert_eq!(first["text"], "Hello there");
    assert_eq!(first["model"], "m-from-mock");
    assert_eq!(first["finish_reason"], "stop");
    assert_eq!(
        first["usage"],
        json!({"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3})
    );
    assert!(first.get("data").is_none());
    assert_eq!(ctx.streamed(), vec!["Hello there", "Hello there"]);

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 2);
    let first: Value = requests[0].body_json().expect("json");
    assert_eq!(first["stream"], true);
    assert_eq!(first["stream_options"]["include_usage"], true);
    assert_eq!(first["temperature"], 0.7);
    assert!(first.get("max_tokens").is_none());
    assert_eq!(first["messages"][0]["role"], "system");
    assert_eq!(first["messages"][0]["content"], "Be brief.");
    assert_eq!(first["messages"][1]["content"], "Hello Ada");
    let second: Value = requests[1].body_json().expect("json");
    assert_eq!(second["messages"][1]["content"], "Hello Bob");
}

#[tokio::test]
async fn memory_loads_and_saves_per_session_without_crossing_sessions_or_workflows() {
    let server = MockServer::start().await;
    mount_stream(&server, "Answer").await;
    let node = ai_node();
    let cred = credential(&format!("{}/v1", server.uri()), Some(KEY));
    let store = Arc::new(MemoryStore::new());
    let mut params = base_params(&cred);
    params["message"] = json!("{{ $json.message }}");
    params["memory"] = json!(true);
    params["memory_session"] = json!("{{ $json.session }}");
    params["memory_limit"] = json!(4);
    let spec = NodeSpec::new("ask", "ai.generate").with_params(params);
    let items = vec![
        item(json!({"session": "a", "message": "Q-A"})),
        item(json!({"session": "b", "message": "Q-B"})),
    ];
    let ctx = build_context(&node, spec, cred, Arc::clone(&store), items.clone());
    let workflow = ctx.run().workflow_id;
    let other_workflow = WorkflowId::new();
    let now = ctx.run().started_at;
    let message = |role, content: &str| ChatMessage {
        role,
        content: content.into(),
        created_at: now,
    };
    store
        .append_messages(
            workflow,
            "a",
            vec![message(ChatRole::User, "old A message")],
        )
        .await
        .expect("seed a");
    store
        .append_messages(
            workflow,
            "b",
            vec![message(ChatRole::User, "old B message")],
        )
        .await
        .expect("seed b");
    store
        .append_messages(
            other_workflow,
            "a",
            vec![message(ChatRole::User, "wrong workflow message")],
        )
        .await
        .expect("seed other workflow");

    node.execute(&ctx, input(items))
        .await
        .expect("step succeeds");

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 2);
    let first: Value = requests[0].body_json().expect("json");
    let first_contents: Vec<&str> = first["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|message| message["content"].as_str().expect("content"))
        .collect();
    assert_eq!(first_contents, vec!["old A message", "Q-A"]);
    let second: Value = requests[1].body_json().expect("json");
    let second_contents: Vec<&str> = second["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|message| message["content"].as_str().expect("content"))
        .collect();
    assert_eq!(second_contents, vec!["old B message", "Q-B"]);

    let session_a = store
        .last_messages(workflow, "a", 10)
        .await
        .expect("read a");
    let contents: Vec<(&ChatRole, &str)> = session_a
        .iter()
        .map(|message| (&message.role, message.content.as_str()))
        .collect();
    assert_eq!(
        contents,
        vec![
            (&ChatRole::User, "old A message"),
            (&ChatRole::User, "Q-A"),
            (&ChatRole::Assistant, "Answer"),
        ]
    );
    let session_b = store
        .last_messages(workflow, "b", 10)
        .await
        .expect("read b");
    let contents: Vec<&str> = session_b
        .iter()
        .map(|message| message.content.as_str())
        .collect();
    assert_eq!(contents, vec!["old B message", "Q-B", "Answer"]);
    let other = store
        .last_messages(other_workflow, "a", 10)
        .await
        .expect("read other workflow");
    let contents: Vec<&str> = other
        .iter()
        .map(|message| message.content.as_str())
        .collect();
    assert_eq!(contents, vec!["wrong workflow message"]);
    assert!(
        store
            .last_messages(workflow, "c", 10)
            .await
            .expect("empty")
            .is_empty()
    );
}

#[tokio::test]
async fn provider_failure_saves_no_memory() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "error": { "message": "Invalid API key" }
        })))
        .mount(&server)
        .await;
    let node = ai_node();
    let cred = credential(&format!("{}/v1", server.uri()), Some(KEY));
    let store = Arc::new(MemoryStore::new());
    let mut params = base_params(&cred);
    params["memory"] = json!(true);
    params["memory_session"] = json!("session");
    let spec = NodeSpec::new("ask", "ai.generate").with_params(params);
    let ctx = build_context(&node, spec, cred, Arc::clone(&store), vec![item(json!({}))]);
    let error = node
        .execute(&ctx, input(vec![item(json!({}))]))
        .await
        .expect_err("401 fails");
    assert_eq!(error.code, "ai_auth");
    assert!(!error.message.contains(KEY));
    let workflow = ctx.run().workflow_id;
    assert!(
        store
            .last_messages(workflow, "session", 10)
            .await
            .expect("read")
            .is_empty()
    );
}

#[tokio::test]
async fn structured_failure_after_repair_saves_no_memory_and_shows_the_problem() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(json_reply(r#"{"answer":"wrong"}"#))
        .mount(&server)
        .await;
    let node = ai_node();
    let cred = credential(&format!("{}/v1", server.uri()), Some(KEY));
    let store = Arc::new(MemoryStore::new());
    let mut params = base_params(&cred);
    params["memory"] = json!(true);
    params["memory_session"] = json!("session");
    params["output_format"] = json!("json_schema");
    params["output_schema"] = json!({
        "type": "object",
        "properties": { "answer": { "type": "integer" } },
        "required": ["answer"],
        "additionalProperties": false
    });
    let spec = NodeSpec::new("ask", "ai.generate").with_params(params);
    let ctx = build_context(&node, spec, cred, Arc::clone(&store), vec![item(json!({}))]);
    let error = node
        .execute(&ctx, input(vec![item(json!({}))]))
        .await
        .expect_err("invalid output fails");
    assert_eq!(error.code, "ai_invalid_output");
    assert!(!error.retryable);
    assert!(error.message.contains("/answer"), "{}", error.message);
    assert!(error.message.contains("integer"), "{}", error.message);
    let details = error.details.expect("details");
    assert_eq!(details["problems"].as_array().map(Vec::len), Some(1));
    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 2, "one repair attempt only");
    let workflow = ctx.run().workflow_id;
    assert!(
        store
            .last_messages(workflow, "session", 10)
            .await
            .expect("read")
            .is_empty()
    );
}

#[tokio::test]
async fn cancelled_step_saves_no_memory_and_sends_no_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let node = ai_node();
    let cred = credential(&format!("{}/v1", server.uri()), Some(KEY));
    let store = Arc::new(MemoryStore::new());
    let mut params = base_params(&cred);
    params["memory"] = json!(true);
    params["memory_session"] = json!("session");
    let spec = NodeSpec::new("ask", "ai.generate").with_params(params);
    let ctx = build_context(&node, spec, cred, Arc::clone(&store), vec![item(json!({}))]);
    ctx.cancelled().cancel();
    let error = node
        .execute(&ctx, input(vec![item(json!({}))]))
        .await
        .expect_err("cancelled");
    assert_eq!(error.code, "cancelled");
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
    let workflow = ctx.run().workflow_id;
    assert!(
        store
            .last_messages(workflow, "session", 10)
            .await
            .expect("read")
            .is_empty()
    );
    server.verify().await;
}

#[tokio::test]
async fn cancellation_during_a_stream_stops_and_saves_no_memory() {
    let delta = json!({
        "model": "m-from-mock",
        "choices": [{ "delta": { "content": "partial" } }]
    });
    let body = format!("data: {delta}\n\n");
    let server = RawServer::streaming(vec![body.into_bytes()], true, Duration::ZERO).await;
    let node = ai_node();
    let cred = credential(&server.base_url, Some(KEY));
    let store = Arc::new(MemoryStore::new());
    let mut params = base_params(&cred);
    params["memory"] = json!(true);
    params["memory_session"] = json!("session");
    let spec = NodeSpec::new("ask", "ai.generate").with_params(params);
    let ctx = build_context(&node, spec, cred, Arc::clone(&store), vec![item(json!({}))]);
    let execute = node.execute(&ctx, input(vec![item(json!({}))]));
    let cancel_after_first_chunk = async {
        loop {
            if !ctx.streamed().is_empty() {
                ctx.cancelled().cancel();
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    let (result, ()) = tokio::join!(execute, cancel_after_first_chunk);
    let error = result.expect_err("cancelled stream fails");
    assert_eq!(error.code, "cancelled");
    assert_eq!(ctx.streamed(), vec!["partial"]);
    let workflow = ctx.run().workflow_id;
    assert!(
        store
            .last_messages(workflow, "session", 10)
            .await
            .expect("read")
            .is_empty()
    );
}

#[tokio::test]
async fn structured_step_outputs_data_without_streaming() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(
            json!({"response_format": {"type": "json_schema"}}),
        ))
        .respond_with(json_reply(r#"{"answer":42}"#))
        .mount(&server)
        .await;
    let node = ai_node();
    let cred = credential(&format!("{}/v1", server.uri()), Some(KEY));
    let mut params = base_params(&cred);
    params["output_format"] = json!("json_schema");
    params["output_schema"] = json!({
        "type": "object",
        "properties": { "answer": { "type": "integer" } },
        "required": ["answer"]
    });
    let spec = NodeSpec::new("ask", "ai.generate").with_params(params);
    let ctx = build_context(&node, spec, cred, Arc::default(), vec![item(json!({}))]);
    let outcome = node
        .execute(&ctx, input(vec![item(json!({}))]))
        .await
        .expect("structured succeeds");
    let items = output_items(outcome);
    assert_eq!(items.len(), 1);
    let json = &items[0].json;
    assert_eq!(json["data"], json!({"answer": 42}));
    assert_eq!(json["text"], r#"{"answer":42}"#);
    assert_eq!(json["model"], "m-from-mock");
    assert_eq!(json["finish_reason"], "stop");
    assert!(ctx.streamed().is_empty());
}

#[tokio::test]
async fn invalid_parameters_and_credentials_are_typed_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let node = ai_node();
    let base_url = format!("{}/v1", server.uri());

    let wrong_type = Credential {
        credential_type: "bearer".into(),
        ..credential(&base_url, Some(KEY))
    };
    let spec = NodeSpec::new("ask", "ai.generate").with_params(base_params(&wrong_type));
    let ctx = build_context(
        &node,
        spec,
        wrong_type.clone(),
        Arc::default(),
        vec![item(json!({}))],
    );
    let error = node
        .execute(&ctx, input(vec![item(json!({}))]))
        .await
        .expect_err("wrong credential type");
    assert_eq!(error.code, "ai_config");

    let no_url = Credential {
        fields: Default::default(),
        ..credential("", None)
    };
    let spec = NodeSpec::new("ask", "ai.generate").with_params(base_params(&no_url));
    let ctx = build_context(
        &node,
        spec,
        no_url.clone(),
        Arc::default(),
        vec![item(json!({}))],
    );
    let error = node
        .execute(&ctx, input(vec![item(json!({}))]))
        .await
        .expect_err("missing base url");
    assert_eq!(error.code, "ai_config");

    let cred = credential(&base_url, Some(KEY));
    let cases = [
        (
            json!({"credential": cred.id.to_string(), "model": "m"}),
            "Enter a message.",
        ),
        (
            json!({
                "credential": cred.id.to_string(),
                "model": "m",
                "message": "Hi",
                "memory": true
            }),
            "Enter a session key or turn off memory.",
        ),
        (
            json!({
                "credential": cred.id.to_string(),
                "model": "m",
                "message": "Hi",
                "output_format": "json_schema"
            }),
            "Enter a JSON Schema for the structured reply.",
        ),
    ];
    for (params, expected) in cases {
        let spec = NodeSpec::new("ask", "ai.generate").with_params(params);
        let ctx = build_context(
            &node,
            spec,
            cred.clone(),
            Arc::default(),
            vec![item(json!({}))],
        );
        let error = node
            .execute(&ctx, input(vec![item(json!({}))]))
            .await
            .expect_err("invalid params");
        assert_eq!(error.code, "invalid_params");
        assert!(error.message.contains(expected), "{}", error.message);
    }
    assert!(
        server
            .received_requests()
            .await
            .expect("requests")
            .is_empty()
    );
    server.verify().await;
}
