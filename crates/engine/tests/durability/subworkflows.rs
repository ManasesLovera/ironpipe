//! Child workflow runs: published versions, links, waiting, cancellation, recursion,
//! and depth.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use ironpipe_core::{
    Clock, Item, ResumeData, RunLauncher, RunMode, RunRequest, RunStatus, StepStatus, VersionId,
    Workflow, WorkflowId,
    store::{RunFilter, RunStore, WorkflowStore},
};
use ironpipe_engine::Engine;
use serde_json::json;
use tokio::time::Instant;

use crate::harness::{
    Fixture, Linear, children, run_workflow, set, step_status, trail, trigger, wait,
    workflow_trigger,
};

fn child_workflow() -> Workflow {
    Linear::new("child", workflow_trigger("call"))
        .then(set("c1").with_params(json!({ "set": { "child": true } })))
        .then(set("c2"))
        .build()
}

fn parent_workflow(child: WorkflowId, wait_for_it: bool) -> Workflow {
    Linear::new("parent", trigger("t"))
        .then(run_workflow("call", child, wait_for_it))
        .then(set("after"))
        .build()
}

#[tokio::test]
async fn a_waiting_parent_uses_the_published_version_and_links_the_child() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let published = child_workflow();
    let (child_id, version_id) = fixture.publish(&published).await;

    // The draft now differs from the published version; the child must use the latter.
    let record = fixture.store.get_workflow(child_id).await.unwrap().unwrap();
    let draft = Linear::new("child draft", workflow_trigger("call"))
        .then(set("draft_only"))
        .build();
    fixture
        .store
        .save_draft(child_id, record.revision, draft, fixture.clock.now())
        .await
        .unwrap();

    let parent = parent_workflow(child_id, true);
    let (run, result) = fixture.run(&engine, &parent).await;
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(trail(&result).last().map(String::as_str), Some("after"));
    assert!(trail(&result).contains(&"c1".to_owned()));
    assert!(!trail(&result).contains(&"draft_only".to_owned()));

    let child_runs = children(&fixture, run).await;
    assert_eq!(child_runs.len(), 1);
    let child = &child_runs[0];
    assert_eq!(child.workflow_id, child_id);
    assert_eq!(child.version_id, Some(version_id));
    assert_eq!(child.parent_run_id, Some(run));
    assert_eq!(child.status, RunStatus::Success);
    assert_eq!(child.mode, RunMode::Manual);
    let state = fixture.state(child.id).await;
    let parent_run = state.run.run.parent.clone().unwrap();
    assert_eq!(
        (
            parent_run.run_id,
            parent_run.node_id.as_str(),
            parent_run.depth
        ),
        (run, "call", 1)
    );
    assert_eq!(state.run.run.workflow_id, child_id);
}

#[tokio::test]
async fn continuing_without_waiting_links_the_child_and_does_not_wait() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let (child_id, _) = fixture.publish(&child_workflow()).await;
    let parent = parent_workflow(child_id, false);
    let (run, result) = fixture.run(&engine, &parent).await;
    assert_eq!(result.status, RunStatus::Success);
    assert!(result.output[0].json.get("child_started").is_some());
    let child_runs = children(&fixture, run).await;
    assert_eq!(child_runs.len(), 1);
    let child_id_run = child_runs[0].id;

    // The child still runs to the end on its own.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if fixture.status(child_id_run).await == Some(RunStatus::Success) {
            break;
        }
        assert!(Instant::now() < deadline, "the child never finished");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    // The parent did not suspend for the child.
    assert!(fixture.suspensions(run).await.is_empty());
}

fn waiting_child() -> Workflow {
    Linear::new("waiting child", workflow_trigger("call"))
        .then(wait("cw").with_params(json!({ "kind": "approval", "resume_url": true })))
        .then(set("cend"))
        .build()
}

async fn start_waiting_family(
    fixture: &Fixture,
    engine: &Engine,
) -> (
    ironpipe_core::RunId,
    ironpipe_core::RunId,
    ironpipe_core::RunHandle,
) {
    let (child_id, _) = fixture.publish(&waiting_child()).await;
    let parent = parent_workflow(child_id, true);
    let handle = fixture.start(engine, &parent).await;
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;
    let child = loop {
        let child_runs = children(fixture, run).await;
        if let Some(child) = child_runs.first()
            && fixture.status(child.id).await == Some(RunStatus::Waiting)
        {
            break child.id;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    };
    (run, child, handle)
}

#[tokio::test]
async fn a_parent_and_child_both_waiting_survive_a_restart() {
    let fixture = Fixture::new().await;
    let (run, child, _handle) = {
        let engine = fixture.engine();
        let (run, child, handle) = start_waiting_family(&fixture, &engine).await;
        drop(handle);
        (run, child, ())
    };
    // A different engine on the same store: the app restarted.
    let engine = fixture.engine();
    engine.recover().await.unwrap();
    let parent_state = fixture.state(run).await;
    assert_eq!(parent_state.run.status, RunStatus::Waiting);
    assert_eq!(
        step_status(&parent_state, "call"),
        Some(StepStatus::Waiting)
    );
    let child_state = fixture.state(child).await;
    assert_eq!(child_state.run.status, RunStatus::Waiting);
    assert_eq!(step_status(&child_state, "cw"), Some(StepStatus::Waiting));
    let parent_suspension = fixture.suspensions(run).await.remove(0);
    assert_eq!(parent_suspension.child_run_ids, vec![child]);
    assert_eq!(fixture.probe.resumes("call"), 0);

    // Resume the child's wait; it finishes, and that wakes its parent by itself.
    let child_suspension = fixture
        .suspensions(child)
        .await
        .into_iter()
        .find(|s| s.node_id == "cw")
        .unwrap();
    engine
        .resume(
            child_suspension.id,
            ResumeData::Submitted(json!({ "yes": true })),
        )
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if fixture.status(run).await == Some(RunStatus::Success) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the parent never finished: {:?}",
            fixture.status(run).await
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let parent_state = fixture.state(run).await;
    assert_eq!(
        step_status(&parent_state, "call"),
        Some(StepStatus::Success)
    );
    assert_eq!(
        step_status(&parent_state, "after"),
        Some(StepStatus::Success)
    );
    assert_eq!(fixture.probe.resumes("call"), 1);
    let child_state = fixture.state(child).await;
    assert_eq!(child_state.run.status, RunStatus::Success);
}

#[tokio::test]
async fn a_child_that_finished_across_a_restart_resumes_its_parent() {
    let fixture = Fixture::new().await;
    let (run, child) = {
        let engine = fixture.engine();
        let (run, child, handle) = start_waiting_family(&fixture, &engine).await;
        drop(handle);
        // The engine goes away while both runs wait, like a restart.
        (run, child)
    };
    let child_suspension = fixture
        .suspensions(child)
        .await
        .into_iter()
        .find(|s| s.node_id == "cw")
        .unwrap();
    let now = fixture.clock.now();
    // Claim the child's wait, then let a new engine recover the claim.
    let outcome = ironpipe_core::store::SuspensionStore::claim(
        &*fixture.store,
        &ironpipe_core::store::ClaimKey::Id(child_suspension.id),
        ResumeData::Submitted(json!({ "late": true })),
        now,
    )
    .await
    .unwrap();
    assert!(matches!(
        outcome,
        ironpipe_core::store::ClaimOutcome::Claimed(_)
    ));
    // recover() continues the claimed child wait and the parent wakes when it ends.
    let engine = fixture.engine();
    engine.recover().await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if fixture.status(child).await == Some(RunStatus::Success)
            && fixture.status(run).await == Some(RunStatus::Success)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "child {:?} parent {:?}",
            fixture.status(child).await,
            fixture.status(run).await
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(
        step_status(&fixture.state(run).await, "after"),
        Some(StepStatus::Success)
    );
}

#[tokio::test]
async fn cancelling_a_parent_cancels_its_waiting_child() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let (run, child, handle) = start_waiting_family(&fixture, &engine).await;
    engine.cancel(run).await.unwrap();
    assert_eq!(handle.result.await.unwrap().status, RunStatus::Cancelled);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if fixture.status(child).await == Some(RunStatus::Cancelled) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the child was not cancelled: {:?}",
            fixture.status(child).await
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let child_state = fixture.state(child).await;
    assert_eq!(child_state.run.status, RunStatus::Cancelled);
    assert_eq!(step_status(&child_state, "cw"), Some(StepStatus::Cancelled));
    let parent_state = fixture.state(run).await;
    assert_eq!(parent_state.run.status, RunStatus::Cancelled);
}

#[tokio::test]
async fn cancelling_a_parent_cancels_a_running_child_it_did_not_wait_for() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let slow_child = Linear::new("slow child", workflow_trigger("call"))
        .then(set("sleepy").with_params(json!({ "sleep_ms": 60_000 })))
        .build();
    let (child_id, _) = fixture.publish(&slow_child).await;
    let parent = Linear::new("parent", trigger("t"))
        .then(run_workflow("call", child_id, false))
        .then(set("hold").with_params(json!({ "sleep_ms": 60_000 })))
        .build();
    let handle = fixture.start(&engine, &parent).await;
    let run = handle.run_id;
    let child = loop {
        let child_runs = children(&fixture, run).await;
        if let Some(child) = child_runs.first()
            && fixture.status(child.id).await == Some(RunStatus::Running)
        {
            break child.id;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    };
    engine.cancel(run).await.unwrap();
    assert_eq!(handle.result.await.unwrap().status, RunStatus::Cancelled);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if fixture.status(child).await == Some(RunStatus::Cancelled) {
            break;
        }
        assert!(Instant::now() < deadline, "the child kept running");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test]
async fn a_child_failure_reaches_the_parent_with_the_child_error() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let failing = Linear::new("failing child", workflow_trigger("call"))
        .then(set("boom").with_params(json!({ "fail": {} })))
        .build();
    let (child_id, _) = fixture.publish(&failing).await;
    let parent = parent_workflow(child_id, true);
    let (run, result) = fixture.run(&engine, &parent).await;
    assert_eq!(result.status, RunStatus::Failed);
    let error = result.error.unwrap();
    assert_eq!(error.node_id.as_deref(), Some("call"));
    assert_eq!(error.error.code, "boom");
    let child = children(&fixture, run).await.remove(0);
    assert_eq!(child.status, RunStatus::Failed);
}

/// Marks a target as a direct self-call, for recursion tests.
fn self_calling(id: WorkflowId) -> Workflow {
    Linear::new("recursive", workflow_trigger("call"))
        .then(run_workflow("next", id, true))
        .build()
}

async fn publish_with_id(fixture: &Fixture, id: WorkflowId, workflow: &Workflow) {
    fixture
        .store
        .create_workflow(id, workflow.clone(), fixture.clock.now())
        .await
        .unwrap();
    let record = fixture.store.get_workflow(id).await.unwrap().unwrap();
    fixture
        .store
        .publish(ironpipe_core::store::Publish {
            workflow_id: id,
            expected_revision: record.revision,
            version_id: VersionId::new(),
            name: "v1".into(),
            description: String::new(),
            triggers: Vec::new(),
            now: fixture.clock.now(),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn direct_recursion_is_rejected_before_a_child_starts() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let a = WorkflowId::new();
    let workflow = self_calling(a);
    publish_with_id(&fixture, a, &workflow).await;
    let handle = engine
        .start(RunRequest {
            run_id: ironpipe_core::RunId::new(),
            workflow_id: a,
            version_id: None,
            definition: workflow.clone(),
            trigger_node: "call".into(),
            mode: RunMode::Manual,
            input: vec![Item::new(json!({ "n": 1 }).as_object().unwrap().clone())],
            target_node: None,
            reuse: std::collections::BTreeMap::new(),
            parent: None,
            dedupe_key: None,
        })
        .await
        .unwrap();
    let run = handle.run_id;
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Failed);
    assert_eq!(result.error.unwrap().error.code, "recursion");
    let state = fixture.state(run).await;
    assert_eq!(step_status(&state, "next"), Some(StepStatus::Failed));
    let step = state.steps.iter().find(|s| s.node_id == "next").unwrap();
    assert_eq!(step.error.as_ref().unwrap().code, "recursion");
    assert!(children(&fixture, run).await.is_empty());
}

#[tokio::test]
async fn indirect_recursion_is_rejected_before_the_second_child_starts() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let a = WorkflowId::new();
    let b = WorkflowId::new();
    let a_flow = Linear::new("a", workflow_trigger("call"))
        .then(run_workflow("call_b", b, true))
        .build();
    let b_flow = Linear::new("b", workflow_trigger("call"))
        .then(run_workflow("call_a", a, true))
        .build();
    publish_with_id(&fixture, a, &a_flow).await;
    publish_with_id(&fixture, b, &b_flow).await;
    // Running a calls b, and b calls a: rejected when a's call to b is examined, because
    // b's definition names a, which is already a caller.
    let handle = engine
        .start(RunRequest {
            run_id: ironpipe_core::RunId::new(),
            workflow_id: a,
            version_id: None,
            definition: a_flow.clone(),
            trigger_node: "call".into(),
            mode: RunMode::Manual,
            input: vec![Item::new(json!({ "n": 1 }).as_object().unwrap().clone())],
            target_node: None,
            reuse: std::collections::BTreeMap::new(),
            parent: None,
            dedupe_key: None,
        })
        .await
        .unwrap();
    let run = handle.run_id;
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Failed);
    assert_eq!(result.error.unwrap().error.code, "recursion");
    assert!(children(&fixture, run).await.is_empty(), "b never started");
    let total = fixture
        .store
        .list_runs(&RunFilter {
            limit: 100,
            ..RunFilter::default()
        })
        .await
        .unwrap();
    assert_eq!(total.runs.len(), 1, "only the root run exists");
}

#[tokio::test]
async fn recursion_through_a_computed_target_is_rejected_before_the_child_starts() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let a = WorkflowId::new();
    let b = WorkflowId::new();
    // a calls b; b resolves its target from the item, so only the chain of callers can
    // see that b would call a again.
    let a_flow = Linear::new("a", workflow_trigger("call"))
        .then(run_workflow("call_b", b, true))
        .build();
    let b_flow = Linear::new("b", workflow_trigger("call"))
        .then(
            ironpipe_core::NodeSpec::new("call_computed", "test.run_workflow").with_params(json!({
                "workflow": "{{ $json.target }}",
                "wait": true,
            })),
        )
        .build();
    publish_with_id(&fixture, a, &a_flow).await;
    publish_with_id(&fixture, b, &b_flow).await;
    let handle = engine
        .start(RunRequest {
            run_id: ironpipe_core::RunId::new(),
            workflow_id: a,
            version_id: None,
            definition: a_flow.clone(),
            trigger_node: "call".into(),
            mode: RunMode::Manual,
            input: vec![Item::new(
                json!({ "n": 1, "target": a.to_string() })
                    .as_object()
                    .unwrap()
                    .clone(),
            )],
            target_node: None,
            reuse: std::collections::BTreeMap::new(),
            parent: None,
            dedupe_key: None,
        })
        .await
        .unwrap();
    let run = handle.run_id;
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Failed);
    assert_eq!(result.error.unwrap().error.code, "recursion");
    // a started b (one child), but b never started another run of a.
    let b_runs = children(&fixture, run).await;
    assert_eq!(b_runs.len(), 1);
    let all = fixture
        .store
        .list_runs(&RunFilter {
            limit: 100,
            ..RunFilter::default()
        })
        .await
        .unwrap();
    assert_eq!(all.runs.len(), 2);
    let b_state = fixture.state(b_runs[0].id).await;
    let step = b_state
        .steps
        .iter()
        .find(|s| s.node_id == "call_computed")
        .unwrap();
    assert_eq!(step.error.as_ref().unwrap().code, "recursion");
}

fn chain_leaf(name: &str) -> Workflow {
    Linear::new(name, workflow_trigger("call"))
        .then(set("leaf"))
        .build()
}

async fn run_chain(
    fixture: &Fixture,
    engine: &Engine,
    ids: &[WorkflowId],
) -> (ironpipe_core::RunId, ironpipe_core::RunResult) {
    let first = ids[0];
    let workflow = {
        let mut linear = Linear::new("root", workflow_trigger("call"));
        linear = linear.then(run_workflow("next", ids[1], true));
        linear.build()
    };
    fixture
        .store
        .create_workflow(first, workflow.clone(), fixture.clock.now())
        .await
        .unwrap();
    let handle = engine
        .start(RunRequest {
            run_id: ironpipe_core::RunId::new(),
            workflow_id: first,
            version_id: None,
            definition: workflow,
            trigger_node: "call".into(),
            mode: RunMode::Manual,
            input: vec![Item::new(json!({ "n": 1 }).as_object().unwrap().clone())],
            target_node: None,
            reuse: std::collections::BTreeMap::new(),
            parent: None,
            dedupe_key: None,
        })
        .await
        .unwrap();
    let run = handle.run_id;
    let result = handle.result.await.unwrap();
    (run, result)
}

#[tokio::test]
async fn ten_levels_of_calls_are_allowed() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    // ids[0] is the depth 0 run started here; ids[1..=10] are depths 1..=10.
    let ids: Vec<WorkflowId> = (0..=10).map(|_| WorkflowId::new()).collect();
    for (level, &id) in ids.iter().enumerate().skip(1) {
        let workflow = if level == 10 {
            chain_leaf("deep leaf")
        } else {
            Linear::new("level", workflow_trigger("call"))
                .then(run_workflow("next", ids[level + 1], true))
                .build()
        };
        publish_with_id(&fixture, id, &workflow).await;
    }
    let (run, result) = run_chain(&fixture, &engine, &ids).await;
    assert_eq!(
        result.status,
        RunStatus::Success,
        "the leaf at depth 10 finished"
    );
    let all = fixture
        .store
        .list_runs(&RunFilter {
            limit: 100,
            ..RunFilter::default()
        })
        .await
        .unwrap();
    assert_eq!(all.runs.len(), 11, "depths 0 to 10");
    // The deepest run is a success and its output flowed all the way back.
    let deepest = all
        .runs
        .iter()
        .filter(|summary| summary.workflow_id == ids[10])
        .collect::<Vec<_>>();
    assert_eq!(deepest.len(), 1);
    assert_eq!(deepest[0].status, RunStatus::Success);
    let trail = trail(&result);
    assert!(trail.contains(&"leaf".to_owned()));
    assert_eq!(trail.last().map(String::as_str), Some("leaf"));
    let _ = run;
}

#[tokio::test]
async fn a_call_past_depth_ten_is_rejected() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let ids: Vec<WorkflowId> = (0..=11).map(|_| WorkflowId::new()).collect();
    for (level, &id) in ids.iter().enumerate().skip(1) {
        let workflow = if level == 11 {
            chain_leaf("too deep")
        } else {
            Linear::new("level", workflow_trigger("call"))
                .then(run_workflow("next", ids[level + 1], true))
                .build()
        };
        publish_with_id(&fixture, id, &workflow).await;
    }
    let (run, result) = run_chain(&fixture, &engine, &ids).await;
    assert_eq!(result.status, RunStatus::Failed);
    assert_eq!(result.error.unwrap().error.code, "max_depth");
    let all = fixture
        .store
        .list_runs(&RunFilter {
            limit: 100,
            ..RunFilter::default()
        })
        .await
        .unwrap();
    // Depths 0..=10 started; the run at depth 11 never did.
    assert_eq!(all.runs.len(), 11);
    assert!(
        all.runs
            .iter()
            .all(|summary| summary.workflow_id != ids[11])
    );
    let at_ten = all
        .runs
        .iter()
        .find(|summary| summary.workflow_id == ids[10])
        .unwrap();
    assert_eq!(at_ten.status, RunStatus::Failed);
    let state = fixture.state(at_ten.id).await;
    let step = state.steps.iter().find(|s| s.node_id == "next").unwrap();
    assert_eq!(step.error.as_ref().unwrap().code, "max_depth");
    // The failure reached the root.
    assert_eq!(fixture.status(run).await, Some(RunStatus::Failed));
}
