//! Credential values must not reach saved data, events, logs, errors, or results.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use ironpipe_core::{OnError, RunEventKind, RunLauncher, RunStatus, testkit::WorkflowBuilder};
use serde_json::json;

use crate::harness::{Harness, first, step, trigger};

const TOKEN: &str = "s3cr3t-token-value";

fn leaking(extra: serde_json::Value) -> ironpipe_core::Workflow {
    let mut params = json!({ "leak": "api" });
    params
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    WorkflowBuilder::new("leak")
        .spec(trigger("t"))
        .spec(step("a").with_params(params))
        .spec(step("b"))
        .edge("t", "a")
        .edge("a", "b")
        .build()
}

#[tokio::test(start_paused = true)]
async fn an_echoed_credential_is_stored_redacted_everywhere() {
    let h = Harness::new();
    h.credentials.add("api", TOKEN);
    let wf = leaking(json!({}));
    let request = h.request(&wf, "t").await;
    let id = request.run_id;
    let watcher = h.watch(id);
    let result = h.engine.start(request).await.unwrap().result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);

    let state = h.state(id).await;
    let events = watcher.await.unwrap();
    for text in [
        format!("{state:?}"),
        format!("{events:?}"),
        format!("{result:?}"),
    ] {
        assert!(!text.contains(TOKEN), "the token leaked: {text}");
    }
    // Embedded in a longer string, the surrounding text stays.
    assert_eq!(first(&result)["echo"], "Bearer [redacted]!");
    let a = state.steps.iter().find(|s| s.node_id == "a").unwrap();
    assert_eq!(a.logs[0].message, "calling with [redacted]");
    // The next step received the value in memory, and its saved input is redacted.
    let b = state.steps.iter().find(|s| s.node_id == "b").unwrap();
    assert_eq!(b.input["main"][0].json["echo"], "Bearer [redacted]!");
    // The streamed text came in two chunks that split the token.
    let streamed: String = events
        .iter()
        .filter_map(|e| match &e.kind {
            RunEventKind::StepText { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, "start [redacted] end");
}

#[tokio::test(start_paused = true)]
async fn secrets_in_errors_and_details_are_redacted() {
    let h = Harness::new();
    h.credentials.add("api", TOKEN);
    let wf = leaking(json!({ "leak_error": true }));
    let request = h.request(&wf, "t").await;
    let id = request.run_id;
    let watcher = h.watch(id);
    let result = h.engine.start(request).await.unwrap().result.await.unwrap();
    assert_eq!(result.status, RunStatus::Failed);
    let error = result.error.clone().unwrap().error;
    assert_eq!(error.message, "rejected [redacted]");
    assert_eq!(error.details.unwrap()["auth"], "Bearer [redacted]");

    let state = h.state(id).await;
    let events = watcher.await.unwrap();
    for text in [format!("{state:?}"), format!("{events:?}")] {
        assert!(!text.contains(TOKEN), "the token leaked: {text}");
    }
    assert_eq!(
        state.run.error.unwrap().error.message,
        "rejected [redacted]"
    );
}

#[tokio::test(start_paused = true)]
async fn handled_errors_do_not_leak_through_the_error_field() {
    let h = Harness::new();
    h.credentials.add("api", TOKEN);
    let mut wf = leaking(json!({ "leak_error": true }));
    wf.nodes[1].on_error = OnError::Continue;
    let request = h.request(&wf, "t").await;
    let id = request.run_id;
    let result = h.engine.start(request).await.unwrap().result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(first(&result)["error"]["message"], "rejected [redacted]");
    assert!(!format!("{:?}", h.state(id).await).contains(TOKEN));
}

#[tokio::test(start_paused = true)]
async fn a_trivially_short_value_is_left_alone() {
    let h = Harness::new();
    h.credentials.add("api", "abc12");
    let (_, result) = h.run(&leaking(json!({}))).await;
    assert_eq!(first(&result)["echo"], "Bearer abc12!");
}

#[tokio::test(start_paused = true)]
async fn a_missing_credential_fails_the_step_with_a_clear_error() {
    let h = Harness::new();
    let (_, result) = h.run(&leaking(json!({}))).await;
    assert_eq!(result.status, RunStatus::Failed);
    assert_eq!(result.error.unwrap().error.code, "credential_not_found");
}
