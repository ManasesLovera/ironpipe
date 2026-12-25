//! Errors, `on_error` modes, panics, and script logs.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use ironpipe_core::{
    LogEntry, LogLevel, OnError, RunStatus, ScriptError, ScriptErrorKind, ScriptOutput, StepStatus,
    testkit::{FakeScriptEngine, WorkflowBuilder},
};
use ironpipe_engine::EngineConfig;
use serde_json::json;

use crate::harness::{Harness, first, status, step, trigger};

#[tokio::test(start_paused = true)]
async fn stop_fails_the_run_and_cancels_the_other_running_steps() {
    let h = Harness::new();
    let wf = WorkflowBuilder::new("stop")
        .spec(trigger("t"))
        .spec(step("bad").with_params(json!({ "fail": {} })))
        .spec(step("slow").with_params(json!({ "sleep_ms": 100_000 })))
        .spec(step("after_bad"))
        .spec(step("after_slow"))
        .edge("t", "bad")
        .edge("t", "slow")
        .edge("bad", "after_bad")
        .edge("slow", "after_slow")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Failed);
    let error = result.error.unwrap();
    assert_eq!(error.node_id.as_deref(), Some("bad"));
    assert_eq!(error.error.code, "boom");
    let state = h.state(id).await;
    assert_eq!(state.run.status, RunStatus::Failed);
    assert_eq!(
        state.run.error.as_ref().unwrap().node_id.as_deref(),
        Some("bad")
    );
    assert_eq!(status(&state, "bad"), Some(StepStatus::Failed));
    assert_eq!(status(&state, "slow"), Some(StepStatus::Cancelled));
    assert_eq!(status(&state, "after_bad"), None);
    assert_eq!(status(&state, "after_slow"), None);
}

#[tokio::test(start_paused = true)]
async fn continue_passes_the_input_on_with_an_error_field() {
    let h = Harness::new();
    let mut bad = step("bad").with_params(json!({ "fail": {} }));
    bad.on_error = OnError::Continue;
    let wf = WorkflowBuilder::new("continue")
        .spec(trigger("t"))
        .spec(bad)
        .spec(step("next"))
        .edge("t", "bad")
        .edge("bad", "next")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    let out = first(&result);
    assert_eq!(out["n"], 1);
    assert_eq!(out["error"]["code"], "boom");
    assert_eq!(out["trail"], json!(["t", "next"]));
    let state = h.state(id).await;
    assert_eq!(status(&state, "bad"), Some(StepStatus::Failed));
    assert!(
        state
            .steps
            .iter()
            .find(|s| s.node_id == "bad")
            .unwrap()
            .error
            .is_some()
    );
}

#[tokio::test(start_paused = true)]
async fn error_output_sends_the_error_to_its_own_output() {
    let h = Harness::new();
    let mut bad = step("bad").with_params(json!({ "fail": {} }));
    bad.on_error = OnError::ErrorOutput;
    let wf = WorkflowBuilder::new("error output")
        .spec(trigger("t"))
        .spec(bad)
        .spec(step("fine"))
        .spec(step("handler"))
        .edge("t", "bad")
        .edge("bad", "fine")
        .connect("bad", "error", "handler", "main")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(
        first(&result)["error"]["message"],
        "The step failed on purpose."
    );
    let state = h.state(id).await;
    assert_eq!(status(&state, "fine"), Some(StepStatus::Skipped));
    assert_eq!(status(&state, "handler"), Some(StepStatus::Success));
}

#[tokio::test(start_paused = true)]
async fn a_panic_becomes_a_failed_step_and_the_engine_keeps_working() {
    let h = Harness::new();
    let wf = WorkflowBuilder::new("panic")
        .spec(trigger("t"))
        .spec(step("boom").with_params(json!({ "panic": true })))
        .edge("t", "boom")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Failed);
    assert_eq!(result.error.as_ref().unwrap().error.code, "panic");
    let state = h.state(id).await;
    assert_eq!(status(&state, "boom"), Some(StepStatus::Failed));
    assert!(
        state
            .steps
            .iter()
            .find(|s| s.node_id == "boom")
            .unwrap()
            .logs[0]
            .message
            .contains("test panic")
    );

    let mut handled = wf.clone();
    handled.nodes[1].on_error = OnError::Continue;
    handled.nodes.push(step("next"));
    handled.edges.push(ironpipe_core::Edge {
        from: "boom".into(),
        output: "main".into(),
        to: "next".into(),
        input: "main".into(),
    });
    let (_, result) = h.run(&handled).await;
    assert_eq!(result.status, RunStatus::Success);
}

fn logged(message: &str) -> LogEntry {
    LogEntry {
        level: LogLevel::Info,
        message: message.to_owned(),
    }
}

#[tokio::test(start_paused = true)]
async fn script_logs_reach_the_step_log_once_on_success_and_on_failure() {
    let mut failure = ScriptError::new(ScriptErrorKind::Runtime, "it threw");
    failure.logs = vec![logged("before the throw"), logged("second line")];
    let script = FakeScriptEngine::new()
        .with_result(
            "good()",
            Ok(ScriptOutput {
                value: json!({ "ok": true }),
                logs: vec![logged("hello"), logged("world")],
            }),
        )
        .with_result("bad()", Err(failure));
    let h = Harness::with(EngineConfig::default(), script);
    let wf = WorkflowBuilder::new("script")
        .spec(trigger("t"))
        .spec(step("good").with_params(json!({ "script": "good()" })))
        .spec(step("bad").with_params(json!({ "script": "bad()" })))
        .edge("t", "good")
        .edge("t", "bad")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.error.as_ref().unwrap().error.code, "script_runtime");
    let state = h.state(id).await;
    let messages = |id: &str| -> Vec<String> {
        state
            .steps
            .iter()
            .find(|s| s.node_id == id)
            .map(|s| s.logs.iter().map(|l| l.message.clone()).collect())
            .unwrap_or_default()
    };
    assert_eq!(messages("bad"), ["before the throw", "second line"]);
    // The other step may have been cancelled by the failure, but if it finished its
    // lines are there exactly once.
    let good = messages("good");
    assert!(good.is_empty() || good == ["hello", "world"], "{good:?}");

    // A run with only the good step shows the success path deterministically.
    let ok = WorkflowBuilder::new("script ok")
        .spec(trigger("t"))
        .spec(step("good").with_params(json!({ "script": "good()" })))
        .edge("t", "good")
        .build();
    let (id, result) = h.run(&ok).await;
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(first(&result)["value"], json!({ "ok": true }));
    let state = h.state(id).await;
    let logs = &state
        .steps
        .iter()
        .find(|s| s.node_id == "good")
        .unwrap()
        .logs;
    assert_eq!(
        logs.iter().map(|l| l.message.as_str()).collect::<Vec<_>>(),
        ["hello", "world"]
    );
}

#[tokio::test(start_paused = true)]
async fn scripts_see_input_earlier_steps_variables_and_the_workflow() {
    let h = Harness::new();
    ironpipe_core::store::VariableStore::set_variable(&*h.store, "greeting", json!("hi"))
        .await
        .unwrap();
    let script = |name: &str, source: &str| step(name).with_params(json!({ "script": source }));
    let wf = WorkflowBuilder::new("scope name")
        .spec(trigger("t"))
        .spec(script("n", "return $json.n"))
        .spec(script("prev", "return $steps.t.json.n"))
        .spec(script("var", "return $vars.greeting"))
        .spec(script("name", "return $workflow.name"))
        .edge("t", "n")
        .edge("n", "prev")
        .edge("prev", "var")
        .edge("var", "name")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success, "{:?}", result.error);
    let state = h.state(id).await;
    let value = |id: &str| {
        state
            .steps
            .iter()
            .find(|s| s.node_id == id)
            .unwrap()
            .output
            .as_ref()
            .unwrap()["main"][0]
            .json["value"]
            .clone()
    };
    assert_eq!(value("n"), 1);
    assert_eq!(value("prev"), 1);
    assert_eq!(value("var"), "hi");
    assert_eq!(value("name"), "scope name");
}
