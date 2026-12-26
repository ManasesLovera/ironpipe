//! The fakes, and the behavior of the shared types.
#![cfg(feature = "testkit")]

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use ironpipe_core::{
    Clock, Credential, CredentialId, EngineError, Item, LogLevel, Node, NodeContext, NodeError,
    NodeGroup, NodeOutcome, NodeRegistry, NodeSpec, ParamField, ParamKind, ResumeData, RunEvent,
    RunEventKind, RunHandle, RunId, RunResult, RunStatus, ScriptError, ScriptErrorKind, Secret,
    StepStatus, StepSummary, SystemClock, TriggerResponse,
    store::{EncryptedBlob, Owner, StoreError, TokenHash},
    testkit::{FakeClock, FakeContext, FakeScriptEngine, MemoryStore, StubNode, conformance},
};
use serde_json::{Value, json};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn memory_store_conforms() {
    conformance::run_all(|| async { MemoryStore::new() }).await;
}

#[allow(clippy::unwrap_used)] // A test helper.
fn item(value: Value) -> Item {
    serde_json::from_value(json!({ "json": value })).unwrap()
}

#[tokio::test]
async fn context_resolves_only_expression_fields_per_item() {
    let node = StubNode::new("x", NodeGroup::Logic)
        .param(ParamField::new("each", "Each", ParamKind::Text).expressions())
        .param(
            ParamField::new("first", "First", ParamKind::Text)
                .expressions()
                .once(),
        )
        .param(ParamField::new("raw", "Raw", ParamKind::Text))
        .param(ParamField::new("limit", "Limit", ParamKind::Number).default_value(5))
        .param(ParamField::new(
            "rows",
            "Rows",
            ParamKind::List(vec![
                ParamField::new("v", "V", ParamKind::Text).expressions(),
                ParamField::new("k", "K", ParamKind::Text),
            ]),
        ));
    let spec = NodeSpec::new("a", "x").with_params(json!({
        "each": "{{ $json.n }}",
        "first": "n={{ $json.n }}{{ $json.none }}",
        "raw": "{{ $json.n }}",
        "rows": [{ "v": "{{ $index }}", "k": "{{ $index }}" }],
    }));
    let ctx = FakeContext::builder(spec)
        .descriptor(node.descriptor())
        .items(vec![item(json!({ "n": 1 })), item(json!({ "n": 2 }))])
        .build();
    assert_eq!(
        ctx.params(1).await.unwrap(),
        json!({
            "each": 2,
            "first": "n=1",
            "raw": "{{ $json.n }}",
            "limit": 5,
            "rows": [{ "v": 1, "k": "{{ $index }}" }],
        })
    );
}

#[tokio::test]
async fn context_reads_names_and_records_what_the_step_does() {
    let engine = FakeScriptEngine::new()
        .with_value("return custom()", json!([1]))
        .with_result(
            "boom",
            Err(ScriptError::new(ScriptErrorKind::Runtime, "boom")),
        );
    let ctx = FakeContext::builder(NodeSpec::new("a", "x"))
        .script_engine(engine)
        .var("region", json!("eu"))
        .step("fetch", vec![item(json!({ "id": 7 }))])
        .build();
    for (source, expected) in [
        ("return $vars.region;", json!("eu")),
        ("return $steps.fetch.json.id", json!(7)),
        ("return custom()", json!([1])),
    ] {
        assert_eq!(ctx.run_script(source, None).await.unwrap(), expected);
    }
    let error = ctx.run_script("boom", Some(0)).await.unwrap_err();
    assert_eq!(error.code, "script_runtime");
    assert!(ctx.run_script("unknown()", None).await.is_err());
    ctx.cancelled().cancel();
    let error = ctx.run_script("1", None).await.unwrap_err();
    assert_eq!(error.code, "cancelled");

    ctx.log(LogLevel::Info, "hello");
    ctx.stream_text("part");
    let response = TriggerResponse {
        status: 204,
        headers: Vec::new(),
        body: Default::default(),
    };
    ctx.respond(response.clone()).await.unwrap();
    assert_eq!(ctx.logs()[0].message, "hello");
    assert_eq!(ctx.streamed(), ["part"]);
    assert_eq!(ctx.responses(), [response]);
    let missing = ctx.credential("nope").await.unwrap_err();
    assert_eq!(missing.code, "credential_not_found");
}

#[tokio::test]
async fn fake_clock_wakes_sleepers_only_when_advanced() {
    let clock = Arc::new(FakeClock::default());
    let deadline = clock.now() + chrono::TimeDelta::seconds(10);
    let sleeper = tokio::spawn({
        let clock = Arc::clone(&clock);
        async move { clock.sleep_until(deadline).await }
    });
    clock.advance(Duration::from_secs(9));
    tokio::task::yield_now().await;
    assert!(!sleeper.is_finished());
    clock.advance(Duration::from_secs(1));
    sleeper.await.unwrap();
    SystemClock
        .sleep_until(deadline - chrono::TimeDelta::days(9999))
        .await;
}

#[tokio::test]
async fn run_handle_delivers_one_response_and_the_result() {
    let (mut reporter, handle) = RunHandle::channel(RunId::new());
    let response = TriggerResponse {
        status: 200,
        headers: Vec::new(),
        body: Default::default(),
    };
    assert!(reporter.respond(response.clone()));
    assert!(!reporter.respond(response.clone()));
    let result = RunResult {
        status: RunStatus::Success,
        output: Vec::new(),
        error: None,
    };
    reporter.finish(Ok(result.clone()));
    assert_eq!(handle.response.await, Some(response));
    assert_eq!(handle.result.await, Ok(result));

    let (reporter, handle) = RunHandle::channel(RunId::new());
    drop(reporter);
    assert_eq!(handle.response.await, None);
    assert_eq!(handle.result.await, Err(EngineError::ShuttingDown));
}

#[tokio::test]
async fn steps_cannot_be_resumed_unless_they_say_so() {
    let node = StubNode::new("x", NodeGroup::Logic);
    let ctx = FakeContext::builder(NodeSpec::new("a", "x")).build();
    let error = node
        .resume(&ctx, BTreeMap::new(), ResumeData::Timer)
        .await
        .unwrap_err();
    assert_eq!(error.code, "not_resumable");
    let input = BTreeMap::from([("main".to_owned(), vec![Item::default()])]);
    let outcome = node.execute(&ctx, input.clone()).await.unwrap();
    assert_eq!(outcome, NodeOutcome::Output(input));
}

#[test]
fn secrets_never_print() {
    const SECRET: &str = "s3cr3t-value";
    let credential = Credential {
        id: CredentialId::new(),
        name: "api".into(),
        credential_type: "bearer".into(),
        fields: BTreeMap::from([("token".into(), Secret::new(SECRET))]),
    };
    assert_eq!(credential.field("token"), Some(SECRET));
    let bytes = SECRET.as_bytes().to_vec();
    let printed = format!(
        "{credential:?} {:#?} {:?} {:?} {:?}",
        credential.fields,
        EncryptedBlob {
            nonce: bytes.clone(),
            ciphertext: bytes.clone()
        },
        TokenHash(bytes.clone()),
        Owner {
            full_name: SECRET.into(),
            email: SECRET.into(),
            password_hash: SECRET.into(),
            created_at: FakeClock::default().now(),
        },
    );
    assert!(!printed.contains(SECRET), "{printed}");
    assert!(!printed.contains(&format!("{}, {}", bytes[0], bytes[1])));
    assert!(printed.contains("token"));
}

#[test]
fn errors_events_and_descriptors_have_stable_json() {
    let error = NodeError::new("limited", "Slow down.")
        .retryable()
        .with_retry_after(Duration::from_secs(2));
    let json = serde_json::to_value(&error).unwrap();
    assert_eq!(json["retry_after_ms"], 2000);
    assert_eq!(serde_json::from_value::<NodeError>(json).unwrap(), error);

    let event = RunEvent {
        id: 3,
        run_id: RunId::new(),
        at: FakeClock::default().now(),
        kind: RunEventKind::StepText {
            node_id: "a".into(),
            text: "hi".into(),
        },
    };
    let json = serde_json::to_value(&event).unwrap();
    assert_eq!(
        (&json["type"], &json["id"]),
        (&json!("step_text"), &json!(3))
    );
    assert_eq!(serde_json::from_value::<RunEvent>(json).unwrap(), event);

    let finished = RunEventKind::StepFinished(StepSummary {
        node_id: "a".into(),
        seq: 1,
        status: StepStatus::Success,
        item_counts: BTreeMap::from([("main".into(), 2)]),
        duration_ms: Some(5),
        error: None,
    });
    let event = RunEvent {
        kind: finished,
        ..event
    };
    let json = serde_json::to_value(&event).unwrap();
    assert_eq!(
        (&json["type"], &json["status"], &json["item_counts"]["main"]),
        (&json!("step_finished"), &json!("success"), &json!(2))
    );
    assert_eq!(serde_json::from_value::<RunEvent>(json).unwrap(), event);

    let field = ParamField::new("c", "C", ParamKind::Credential("bearer"));
    assert_eq!(
        serde_json::to_value(field).unwrap()["kind"],
        json!({ "type": "credential", "value": "bearer" })
    );
    assert_eq!(RunStatus::Waiting.as_str(), "waiting");
    assert_eq!("waiting".parse(), Ok(RunStatus::Waiting));
    assert!("nope".parse::<RunStatus>().is_err());
    assert!(
        StoreError::not_found("run", "1")
            .to_string()
            .contains("run 1")
    );
}

#[test]
#[should_panic(expected = "registered twice")]
fn registering_a_step_twice_is_a_bug() {
    let mut registry = NodeRegistry::new();
    registry.register(StubNode::new("x", NodeGroup::Logic));
    registry.register(StubNode::new("x", NodeGroup::Logic));
}
