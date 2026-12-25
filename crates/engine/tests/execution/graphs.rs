//! Graph shapes: joins, skipped edges, disabled steps, triggers, targets.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use ironpipe_core::{
    EngineError, Item, PortMap, RunEventKind, RunLauncher, RunMode, RunStatus, StepStatus,
    VersionId, store::RunStore, testkit::WorkflowBuilder,
};
use serde_json::json;

use crate::harness::{Harness, first, item, status, step, trigger};

fn trail(result: &ironpipe_core::RunResult) -> serde_json::Value {
    first(result)["trail"].clone()
}

#[tokio::test(start_paused = true)]
async fn linear_run_passes_items_along() {
    let h = Harness::new();
    let wf = WorkflowBuilder::new("linear")
        .spec(trigger("t"))
        .spec(step("a"))
        .spec(step("b"))
        .edge("t", "a")
        .edge("a", "b")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(trail(&result), json!(["t", "a", "b"]));
    assert_eq!(first(&result)["n"], 1);

    let state = h.state(id).await;
    assert_eq!(state.run.status, RunStatus::Success);
    assert!(state.run.started_at.is_some() && state.run.ended_at.is_some());
    let order: Vec<_> = state
        .steps
        .iter()
        .map(|s| (s.node_id.as_str(), s.seq))
        .collect();
    assert_eq!(order, [("t", 1), ("a", 2), ("b", 3)]);
    assert!(
        state
            .steps
            .iter()
            .all(|s| s.status == StepStatus::Success && s.attempts == 1)
    );
}

#[tokio::test(start_paused = true)]
async fn an_unused_branch_is_skipped_and_the_skip_spreads() {
    let h = Harness::new();
    let wf = WorkflowBuilder::new("branch")
        .spec(trigger("t"))
        .spec(step("choose").with_params(json!({ "outputs": ["yes", "no"], "emit": ["yes"] })))
        .spec(step("on_yes"))
        .spec(step("on_no"))
        .spec(step("after_no"))
        .connect("t", "main", "choose", "main")
        .connect("choose", "yes", "on_yes", "main")
        .connect("choose", "no", "on_no", "main")
        .edge("on_no", "after_no")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    let state = h.state(id).await;
    assert_eq!(status(&state, "on_yes"), Some(StepStatus::Success));
    assert_eq!(status(&state, "on_no"), Some(StepStatus::Skipped));
    assert_eq!(status(&state, "after_no"), Some(StepStatus::Skipped));
    let skipped = state.steps.iter().find(|s| s.node_id == "on_no").unwrap();
    assert!(skipped.started_at.is_none() && skipped.attempts == 0 && skipped.output.is_none());
    assert_eq!(h.probe.started("on_no"), 0);
    assert_eq!(h.probe.started("after_no"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_join_runs_once_with_inputs_in_edge_order() {
    let h = Harness::new();
    // The edge from `b` comes first in the file, so its items come first.
    let wf = WorkflowBuilder::new("join")
        .spec(trigger("t"))
        .spec(step("a"))
        .spec(step("b"))
        .spec(step("j"))
        .edge("t", "a")
        .edge("t", "b")
        .edge("b", "j")
        .edge("a", "j")
        .connect("a", "main", "j", "other")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(h.probe.started("j"), 1);
    let state = h.state(id).await;
    let input = &state.steps.iter().find(|s| s.node_id == "j").unwrap().input;
    let trails = |port: &str| -> Vec<serde_json::Value> {
        input[port]
            .iter()
            .map(|i| i.json["trail"].clone())
            .collect()
    };
    assert_eq!(trails("main"), [json!(["t", "b"]), json!(["t", "a"])]);
    assert_eq!(trails("other"), [json!(["t", "a"])]);
}

#[tokio::test(start_paused = true)]
async fn a_diamond_runs_its_join_once() {
    let h = Harness::new();
    let wf = WorkflowBuilder::new("diamond")
        .spec(trigger("t"))
        .spec(step("a"))
        .spec(step("b"))
        .spec(step("d"))
        .edge("t", "a")
        .edge("t", "b")
        .edge("a", "d")
        .edge("b", "d")
        .build();
    let (_, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(h.probe.started("d"), 1);
    assert_eq!(result.output.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_join_with_one_skipped_edge_still_runs() {
    let h = Harness::new();
    let wf = WorkflowBuilder::new("half")
        .spec(trigger("t"))
        .spec(step("choose").with_params(json!({ "outputs": ["yes", "no"], "emit": ["yes"] })))
        .spec(step("on_yes"))
        .spec(step("on_no"))
        .spec(step("j"))
        .spec(step("only_no"))
        .edge("t", "choose")
        .connect("choose", "yes", "on_yes", "main")
        .connect("choose", "no", "on_no", "main")
        .edge("on_yes", "j")
        .edge("on_no", "j")
        .edge("on_no", "only_no")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    let state = h.state(id).await;
    assert_eq!(status(&state, "j"), Some(StepStatus::Success));
    assert_eq!(status(&state, "only_no"), Some(StepStatus::Skipped));
    assert_eq!(h.probe.started("j"), 1);
    // `j` only got the items of the edge that was delivered.
    assert_eq!(
        first(&result)["trail"],
        json!(["t", "choose", "on_yes", "j"])
    );
}

#[tokio::test(start_paused = true)]
async fn a_disabled_step_passes_its_main_input_through() {
    let h = Harness::new();
    let mut off = step("off");
    off.disabled = true;
    let wf = WorkflowBuilder::new("disabled")
        .spec(trigger("t"))
        .spec(off)
        .spec(step("c"))
        .edge("t", "off")
        .edge("off", "c")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(trail(&result), json!(["t", "c"]));
    assert_eq!(h.probe.started("off"), 0);
    let state = h.state(id).await;
    let off = state.steps.iter().find(|s| s.node_id == "off").unwrap();
    assert_eq!((off.status, off.attempts), (StepStatus::Success, 0));
}

#[tokio::test(start_paused = true)]
async fn always_output_makes_an_empty_step_emit_one_empty_item() {
    let h = Harness::new();
    let mut quiet = step("quiet").with_params(json!({ "emit": [] }));
    quiet.always_output = true;
    let silent = step("silent").with_params(json!({ "emit": [] }));
    let wf = WorkflowBuilder::new("always")
        .spec(trigger("t"))
        .spec(quiet)
        .spec(silent)
        .spec(step("after_quiet"))
        .spec(step("after_silent"))
        .edge("t", "quiet")
        .edge("t", "silent")
        .edge("quiet", "after_quiet")
        .edge("silent", "after_silent")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    let state = h.state(id).await;
    assert_eq!(status(&state, "after_quiet"), Some(StepStatus::Success));
    assert_eq!(status(&state, "after_silent"), Some(StepStatus::Skipped));
    let quiet = state.steps.iter().find(|s| s.node_id == "quiet").unwrap();
    assert_eq!(quiet.output.as_ref().unwrap()["main"], [Item::default()]);
}

#[tokio::test(start_paused = true)]
async fn mock_output_applies_only_to_manual_runs_of_a_draft() {
    let mut mocked = step("a");
    mocked.mock_output = Some(vec![item(json!({ "mock": true }))]);
    let wf = WorkflowBuilder::new("mock")
        .spec(trigger("t"))
        .spec(mocked)
        .spec(step("b"))
        .edge("t", "a")
        .edge("a", "b")
        .build();

    let h = Harness::new();
    let (id, result) = h.run(&wf).await;
    assert_eq!(h.probe.started("a"), 0);
    assert_eq!(first(&result)["mock"], true);
    assert_eq!(status(&h.state(id).await, "a"), Some(StepStatus::Success));

    let h = Harness::new();
    let mut request = h.request(&wf, "t").await;
    request.mode = RunMode::Published;
    request.version_id = Some(VersionId::new());
    let result = h.engine.start(request).await.unwrap().result.await.unwrap();
    assert_eq!(h.probe.started("a"), 1);
    assert!(first(&result).get("mock").is_none());
}

#[tokio::test(start_paused = true)]
async fn a_run_follows_only_the_chosen_trigger() {
    let h = Harness::new();
    let wf = WorkflowBuilder::new("two triggers")
        .spec(trigger("t"))
        .spec(trigger("other"))
        .spec(step("a"))
        .spec(step("b"))
        .spec(step("j"))
        .edge("t", "a")
        .edge("other", "b")
        .edge("a", "j")
        .edge("b", "j")
        .build();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(trail(&result), json!(["t", "a", "j"]));
    let state = h.state(id).await;
    let ids: Vec<_> = state.steps.iter().map(|s| s.node_id.as_str()).collect();
    assert_eq!(ids, ["t", "a", "j"]);
    assert_eq!(h.probe.started("other"), 0);
    assert_eq!(h.probe.started("b"), 0);

    // The other trigger gets its own run of the same workflow.
    let h = Harness::new();
    let request = h.request(&wf, "other").await;
    let result = h.engine.start(request).await.unwrap().result.await.unwrap();
    assert_eq!(trail(&result), json!(["other", "b", "j"]));
    assert_eq!(h.probe.started("a"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_run_stops_at_the_target_and_reuses_earlier_output() {
    let h = Harness::new();
    let wf = WorkflowBuilder::new("target")
        .spec(trigger("t"))
        .spec(step("a"))
        .spec(step("b"))
        .spec(step("c"))
        .edge("t", "a")
        .edge("a", "b")
        .edge("b", "c")
        .build();
    let mut request = h.request(&wf, "t").await;
    request.target_node = Some("b".into());
    request.reuse = BTreeMap::from([(
        "a".to_owned(),
        PortMap::from([("main".to_owned(), vec![item(json!({ "from_a": 7 }))])]),
    )]);
    let handle = h.engine.start(request).await.unwrap();
    let id = handle.run_id;
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(first(&result), json!({ "from_a": 7, "trail": ["b"] }));
    assert_eq!(
        h.probe.started("t") + h.probe.started("a") + h.probe.started("c"),
        0
    );
    let state = h.state(id).await;
    assert_eq!(state.steps.len(), 1);

    // Without reused output the run goes from the trigger up to the target only.
    let h = Harness::new();
    let mut request = h.request(&wf, "t").await;
    request.target_node = Some("b".into());
    let result = h.engine.start(request).await.unwrap().result.await.unwrap();
    assert_eq!(trail(&result), json!(["t", "a", "b"]));
    assert_eq!(h.probe.started("c"), 0);
}

#[tokio::test(start_paused = true)]
async fn invalid_requests_are_refused_before_anything_is_stored() {
    let h = Harness::new();
    let cyclic = WorkflowBuilder::new("cycle")
        .spec(trigger("t"))
        .spec(step("a"))
        .spec(step("b"))
        .edge("t", "a")
        .edge("a", "b")
        .edge("b", "a")
        .build();
    let request = h.request(&cyclic, "t").await;
    let id = request.run_id;
    let error = h.engine.start(request).await.unwrap_err();
    assert!(matches!(error, EngineError::Invalid { ref issues, .. } if !issues.is_empty()));
    assert!(h.store.load_run(id).await.unwrap().is_none());

    let ok = WorkflowBuilder::new("ok")
        .spec(trigger("t"))
        .spec(step("a"))
        .edge("t", "a")
        .build();
    let mut request = h.request(&ok, "a").await;
    assert!(matches!(
        h.engine.start(request.clone()).await,
        Err(EngineError::Invalid { .. })
    ));
    request.trigger_node = "t".into();
    request.target_node = Some("missing".into());
    assert!(matches!(
        h.engine.start(request).await,
        Err(EngineError::Invalid { .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn the_event_stream_replays_to_the_stored_state() {
    let h = Harness::new();
    let wf = WorkflowBuilder::new("events")
        .spec(trigger("t"))
        .spec(step("choose").with_params(json!({ "outputs": ["yes", "no"], "emit": ["yes"] })))
        .spec(step("flaky").with_params(json!({ "fail": { "times": 1, "retryable": true } })))
        .spec(step("skipped"))
        .edge("t", "choose")
        .connect("choose", "yes", "flaky", "main")
        .connect("choose", "no", "skipped", "main")
        .build();
    let mut flaky = wf.clone();
    flaky.nodes[2].retry.max_attempts = 2;
    flaky.nodes[2].retry.delay_ms = 10;
    let request = h.request(&flaky, "t").await;
    let id = request.run_id;
    let watcher = h.watch(id);
    let handle = h.engine.start(request).await.unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    let events = watcher.await.unwrap();
    let state = h.state(id).await;

    assert!(events.windows(2).all(|w| w[0].id < w[1].id));
    assert!(matches!(
        events.first().unwrap().kind,
        RunEventKind::RunStarted
    ));
    assert!(matches!(
        events.last().unwrap().kind,
        RunEventKind::RunFinished {
            status: RunStatus::Success,
            ..
        }
    ));
    for step in &state.steps {
        let finished: Vec<_> = events
            .iter()
            .filter_map(|e| match &e.kind {
                RunEventKind::StepFinished(s) if s.node_id == step.node_id => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(finished.len(), 1, "one finish per step: {}", step.node_id);
        assert_eq!(
            (finished[0].status, finished[0].seq),
            (step.status, step.seq)
        );
        let started = events
            .iter()
            .filter(|e| matches!(&e.kind, RunEventKind::StepStarted { node_id, .. } if *node_id == step.node_id))
            .count();
        assert_eq!(started, step.attempts as usize);
    }
}
