//! Limits: parallel steps, concurrent runs, queueing, and starting stored runs.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{collections::BTreeMap, time::Duration};

use ironpipe_core::{
    EngineError, RunLauncher, RunMode, RunStatus, Workflow,
    store::{NewRun, RunStore},
    testkit::{FakeScriptEngine, WorkflowBuilder},
};
use ironpipe_engine::EngineConfig;
use serde_json::json;
use tokio::time::Instant;

use crate::harness::{Harness, item, step, trigger};

#[tokio::test(start_paused = true)]
async fn at_most_four_steps_of_a_run_execute_at_once() {
    let h = Harness::new();
    let mut builder = WorkflowBuilder::new("wide").spec(trigger("t"));
    for i in 0..6 {
        let id = format!("s{i}");
        builder = builder
            .spec(step(&id).with_params(json!({ "sleep_ms": 100 })))
            .edge("t", &id);
    }
    let began = Instant::now();
    let (_, result) = h.run(&builder.build()).await;
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(
        h.probe
            .max_running
            .load(std::sync::atomic::Ordering::SeqCst),
        4
    );
    assert_eq!(
        began.elapsed(),
        Duration::from_millis(200),
        "two waves of steps"
    );
}

fn gated(name: &str) -> Workflow {
    WorkflowBuilder::new(name)
        .spec(trigger("t"))
        .spec(step(name).with_params(json!({ "gate": "go" })))
        .edge("t", name)
        .build()
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(10)).await;
}

#[tokio::test(start_paused = true)]
async fn runs_over_the_limit_queue_in_order_and_all_finish() {
    let h = Harness::with(
        EngineConfig {
            max_concurrent_runs: 2,
        },
        FakeScriptEngine::new(),
    );
    let mut handles = Vec::new();
    for i in 0..5 {
        handles.push(h.start(&gated(&format!("s{i}"))).await);
    }
    settle().await;
    let mut statuses = Vec::new();
    for handle in &handles {
        statuses.push(h.state(handle.run_id).await.run.status);
    }
    assert_eq!(
        statuses,
        [
            RunStatus::Running,
            RunStatus::Running,
            RunStatus::Queued,
            RunStatus::Queued,
            RunStatus::Queued
        ]
    );
    // Release one at a time: the queue moves forward in the order runs were started.
    h.probe.gate("go").add_permits(1);
    settle().await;
    let started: Vec<String> = h
        .probe
        .starts
        .lock()
        .unwrap()
        .iter()
        .filter(|id| id.starts_with('s'))
        .cloned()
        .collect();
    assert_eq!(started, ["s0", "s1", "s2"]);
    h.probe.gate("go").add_permits(10);
    for handle in handles {
        assert_eq!(handle.result.await.unwrap().status, RunStatus::Success);
    }
    let started: Vec<String> = h
        .probe
        .starts
        .lock()
        .unwrap()
        .iter()
        .filter(|id| id.starts_with('s'))
        .cloned()
        .collect();
    assert_eq!(started, ["s0", "s1", "s2", "s3", "s4"]);
}

#[tokio::test(start_paused = true)]
async fn a_queued_run_can_be_cancelled_and_a_failed_run_frees_its_slot() {
    let h = Harness::with(
        EngineConfig {
            max_concurrent_runs: 1,
        },
        FakeScriptEngine::new(),
    );
    let first = h.start(&gated("first")).await;
    let mut failing = gated("second");
    failing.nodes[1].params = json!({ "fail": {} });
    let second = h.start(&failing).await;
    let third = h.start(&gated("third")).await;
    settle().await;
    assert_eq!(h.state(second.run_id).await.run.status, RunStatus::Queued);

    h.engine.cancel(third.run_id).await.unwrap();
    let cancelled = third.result.await.unwrap();
    assert_eq!(cancelled.status, RunStatus::Cancelled);
    assert_eq!(h.state(third.run_id).await.run.status, RunStatus::Cancelled);

    h.probe.gate("go").add_permits(1);
    assert_eq!(first.result.await.unwrap().status, RunStatus::Success);
    assert_eq!(second.result.await.unwrap().status, RunStatus::Failed);
}

fn stored_run(h: &Harness, request: &ironpipe_core::RunRequest) -> NewRun {
    NewRun {
        id: request.run_id,
        workflow_id: request.workflow_id,
        version_id: None,
        definition: request.definition.clone(),
        trigger_node: request.trigger_node.clone(),
        mode: RunMode::Published,
        input: vec![item(json!({ "stored": true }))],
        target_node: None,
        reuse: BTreeMap::new(),
        parent: None,
        dedupe_key: Some("fire:1".to_owned()),
        created_at: ironpipe_core::Clock::now(&*h.clock),
    }
}

#[tokio::test(start_paused = true)]
async fn a_run_already_queued_in_the_store_is_started_not_created_again() {
    let h = Harness::new();
    let wf = WorkflowBuilder::new("queued")
        .spec(trigger("t"))
        .spec(step("a"))
        .edge("t", "a")
        .build();
    let request = h.request(&wf, "t").await;
    h.store.create_run(stored_run(&h, &request)).await.unwrap();

    let id = request.run_id;
    let result = h
        .engine
        .start(request.clone())
        .await
        .unwrap()
        .result
        .await
        .unwrap();
    assert_eq!(result.status, RunStatus::Success);
    // The stored run is what ran, so its own input was used.
    assert_eq!(result.output[0].json["stored"], true);
    assert_eq!(h.state(id).await.run.status, RunStatus::Success);

    // Starting it again finds a run that is no longer queued.
    assert!(matches!(
        h.engine.start(request).await,
        Err(EngineError::Conflict(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn a_second_start_with_the_same_id_or_key_is_a_conflict() {
    let h = Harness::new();
    let wf = gated("g");
    let request = h.request(&wf, "t").await;
    let first = h.engine.start(request.clone()).await.unwrap();
    assert!(matches!(
        h.engine.start(request.clone()).await,
        Err(EngineError::Conflict(_))
    ));

    let mut keyed = h.request(&gated("k"), "t").await;
    keyed.dedupe_key = Some("same".into());
    let mut other = h.request(&gated("k2"), "t").await;
    other.dedupe_key = Some("same".into());
    let _kept = h.engine.start(keyed).await.unwrap();
    assert!(matches!(
        h.engine.start(other).await,
        Err(EngineError::Conflict(_))
    ));

    h.probe.gate("go").add_permits(10);
    assert_eq!(first.result.await.unwrap().status, RunStatus::Success);
}

#[tokio::test(start_paused = true)]
async fn a_run_for_an_unknown_workflow_is_not_found_and_shutdown_refuses_new_runs() {
    let h = Harness::new();
    let wf = WorkflowBuilder::new("x").spec(trigger("t")).build();
    let mut request = h.request(&wf, "t").await;
    request.workflow_id = ironpipe_core::WorkflowId::new();
    assert!(matches!(
        h.engine.start(request).await,
        Err(EngineError::NotFound(_))
    ));

    h.engine.shutdown();
    let request = h.request(&wf, "t").await;
    assert!(matches!(
        h.engine.start(request).await,
        Err(EngineError::ShuttingDown)
    ));
}
