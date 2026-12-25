//! Regressions for the review findings: early resumes, cancellation while settling,
//! active-time accounting across waits, child results before deletion, and a step that
//! waits again.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    sync::{Arc, Mutex, atomic::AtomicUsize},
    time::Duration,
};

use chrono::{DateTime, TimeDelta, Utc};
use ironpipe_core::{
    Clock, EngineError, Item, NodeRegistry, ResumeData, RunLauncher, RunMode, RunRequest,
    RunStatus, SaveRuns, StepStatus, Workflow, WorkflowId,
    store::{ClaimKey, RunState, RunStore, Store, SuspensionStore},
    testkit::FakeScriptEngine,
};
use ironpipe_engine::{Engine, EngineConfig, EngineDeps};
use serde_json::json;
use tokio::time::Instant;

use crate::harness::{
    CrashStore, Fixture, Kind, Linear, Probe, TestNode, children, run_workflow, set, step_status,
    trail, trigger, wait, workflow_trigger,
};

async fn wait_for(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < deadline, "condition never became true");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test]
async fn a_child_that_finished_before_its_parent_saved_its_wait_still_resumes_the_parent() {
    let fixture = Fixture::new().await;
    let crash = Arc::new(CrashStore {
        inner: Arc::clone(&fixture.store),
        limit: usize::MAX,
        writes: AtomicUsize::new(0),
        delay_suspension_for_run: Mutex::new(None),
        delay_save_step: Mutex::new(None),
    });
    let engine = fixture.engine_with_store(crash.clone(), EngineConfig::default());
    let child = Linear::new("fast child", workflow_trigger("call"))
        .then(set("leaf"))
        .build();
    let (child_id, _) = fixture.publish(&child).await;
    let parent = Linear::new("parent", trigger("t"))
        .then(set("pre").with_params(json!({ "gate": "go" })))
        .then(run_workflow("call", child_id, true))
        .then(set("after"))
        .build();
    let handle = fixture.start(&engine, &parent).await;
    let run = handle.run_id;
    // Hold the parent before its call, then make its suspension wait until the child
    // has ended, so the child finishes before the parent's suspension exists.
    wait_for(|| fixture.probe.starts("pre") >= 1).await;
    crash.delay_suspension_for(run);
    fixture.probe.gate("go").add_permits(1);
    let result = tokio::time::timeout(Duration::from_secs(5), handle.result)
        .await
        .expect("the run did not wedge")
        .unwrap();
    assert_eq!(result.status, RunStatus::Success);
    let trail = trail(&result);
    assert!(trail.contains(&"leaf".to_owned()), "{trail:?}");
    assert_eq!(trail.last().map(String::as_str), Some("after"));
    let state = fixture.state(run).await;
    assert_eq!(step_status(&state, "call"), Some(StepStatus::Success));
    let child_runs = children(&fixture, run).await;
    assert_eq!(child_runs.len(), 1);
    assert_eq!(child_runs[0].status, RunStatus::Success);
}

#[tokio::test]
async fn a_child_with_save_runs_none_is_kept_until_its_result_is_consumed_then_deleted() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let mut child = Linear::new("discarding child", workflow_trigger("call"))
        .then(wait("cw").with_params(json!({ "kind": "approval" })))
        .then(set("leaf"))
        .build();
    child.settings.save_runs = SaveRuns::None;
    let (child_id, _) = fixture.publish(&child).await;
    let parent = Linear::new("parent", trigger("t"))
        .then(run_workflow("call", child_id, true))
        .then(set("after"))
        .build();
    let handle = fixture.start(&engine, &parent).await;
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;
    let child_run = children(&fixture, run).await.remove(0).id;
    fixture.wait_status(child_run, RunStatus::Waiting).await;
    // While the parent waits for it, the child that would not be kept is still there.
    assert!(fixture.store.load_run(child_run).await.unwrap().is_some());

    let child_suspension = fixture.suspensions(child_run).await.remove(0);
    engine
        .resume(child_suspension.id, ResumeData::Submitted(json!(1)))
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), handle.result)
        .await
        .expect("the parent did not finish")
        .unwrap();
    assert_eq!(result.status, RunStatus::Success);
    let trail = trail(&result);
    assert!(
        trail.contains(&"leaf".to_owned()),
        "the parent received the child's output: {trail:?}"
    );
    assert_eq!(trail.last().map(String::as_str), Some("after"));
    // Once the parent has consumed the result, the child run is removed.
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.store.load_run(child_run).await.unwrap().is_some() {
        assert!(
            Instant::now() < deadline,
            "the child run with save_runs none was not deleted"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(children(&fixture, run).await.is_empty());
    let state = fixture.state(run).await;
    assert_eq!(step_status(&state, "call"), Some(StepStatus::Success));
}

#[tokio::test]
async fn cancelling_while_an_inline_step_is_being_saved_cancels_the_run() {
    let fixture = Fixture::new().await;
    let crash = Arc::new(CrashStore {
        inner: Arc::clone(&fixture.store),
        limit: usize::MAX,
        writes: AtomicUsize::new(0),
        delay_suspension_for_run: Mutex::new(None),
        delay_save_step: Mutex::new(None),
    });
    let engine = fixture.engine_with_store(crash.clone(), EngineConfig::default());
    let mut hold = set("hold");
    hold.disabled = true;
    let workflow = ironpipe_core::testkit::WorkflowBuilder::new("settling")
        .spec(trigger("t"))
        .spec(wait("w").with_params(json!({ "kind": "approval" })))
        .spec(set("slow").with_params(json!({ "gate": "go" })))
        .spec(hold)
        .edge("t", "w")
        .edge("t", "slow")
        .edge("slow", "hold")
        .build();
    let handle = fixture.start(&engine, &workflow).await;
    let run = handle.run_id;
    // Wait until the wait branch is suspended and the slow branch is running.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = fixture.state(run).await;
        if step_status(&state, "w") == Some(StepStatus::Waiting)
            && fixture.probe.starts("slow") >= 1
        {
            break;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    crash.delay_save_of("hold", Duration::from_millis(200));
    fixture.probe.gate("go").add_permits(1);
    // The slow step finishes; the driver is now saving the disabled step inline.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = fixture.state(run).await;
        if step_status(&state, "slow") == Some(StepStatus::Success) {
            break;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    engine.cancel(run).await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), handle.result)
        .await
        .expect("the run did not end")
        .unwrap();
    assert_eq!(
        result.status,
        RunStatus::Cancelled,
        "the cancel was not lost"
    );
    let state = fixture.state(run).await;
    assert_eq!(state.run.status, RunStatus::Cancelled);
    assert_eq!(step_status(&state, "w"), Some(StepStatus::Cancelled));
    let suspension = fixture.suspensions(run).await.remove(0);
    assert!(suspension.claimed_at.is_none());
    assert!(suspension.cancelled_at.is_some());
}

struct MemoryEngine {
    engine: Engine,
    store: Arc<dyn Store>,
    probe: Arc<Probe>,
    clock: Arc<dyn Clock>,
}

/// A clock that follows tokio's time, which pauses and advances in tests.
#[derive(Debug)]
struct TickingClock {
    base: DateTime<Utc>,
    origin: tokio::time::Instant,
}

impl TickingClock {
    fn new() -> Self {
        Self {
            base: DateTime::from_timestamp_millis(1_767_225_600_000).unwrap(),
            origin: tokio::time::Instant::now(),
        }
    }
}

#[async_trait::async_trait]
impl Clock for TickingClock {
    fn now(&self) -> DateTime<Utc> {
        let elapsed = self.origin.elapsed();
        self.base + TimeDelta::from_std(elapsed).unwrap_or_else(|_| TimeDelta::zero())
    }

    async fn sleep_until(&self, deadline: DateTime<Utc>) {
        loop {
            let now = self.now();
            if now >= deadline {
                break;
            }
            let wait = (deadline - now).to_std().unwrap_or_default();
            tokio::time::sleep(wait).await;
        }
    }
}

fn memory_engine() -> MemoryEngine {
    let store = Arc::new(ironpipe_core::testkit::MemoryStore::new());
    let probe = Arc::new(Probe::default());
    let mut registry = NodeRegistry::new();
    for kind in [
        Kind::Trigger,
        Kind::WorkflowTrigger,
        Kind::Set,
        Kind::Http,
        Kind::Wait,
        Kind::RunWorkflow,
    ] {
        registry.register(TestNode::new(kind, Arc::clone(&probe)));
    }
    let clock: Arc<dyn Clock> = Arc::new(TickingClock::new());
    struct NoCredentials;
    #[async_trait::async_trait]
    impl ironpipe_core::CredentialResolver for NoCredentials {
        async fn get(
            &self,
            id: &str,
        ) -> Result<ironpipe_core::Credential, ironpipe_core::CredentialError> {
            Err(ironpipe_core::CredentialError::NotFound(id.to_owned()))
        }
    }
    let engine = Engine::new(
        EngineDeps {
            clock: clock.clone(),
            store: store.clone(),
            script: Arc::new(FakeScriptEngine::new()),
            registry: Arc::new(registry.clone()),
            credentials: Arc::new(NoCredentials),
            http: reqwest::Client::new(),
        },
        EngineConfig::default(),
    );
    MemoryEngine {
        engine,
        store,
        probe,
        clock,
    }
}

impl MemoryEngine {
    async fn start(&self, workflow: &Workflow) -> ironpipe_core::RunHandle {
        let workflow_id = WorkflowId::new();
        self.store
            .create_workflow(workflow_id, workflow.clone(), self.clock.now())
            .await
            .unwrap();
        self.engine
            .start(RunRequest {
                run_id: ironpipe_core::RunId::new(),
                workflow_id,
                version_id: None,
                definition: workflow.clone(),
                trigger_node: "t".into(),
                mode: RunMode::Manual,
                input: vec![Item::new(json!({ "n": 1 }).as_object().unwrap().clone())],
                target_node: None,
                reuse: std::collections::BTreeMap::new(),
                parent: None,
                dedupe_key: None,
            })
            .await
            .unwrap()
    }
}

#[tokio::test(start_paused = true)]
async fn the_run_timeout_counts_active_time_and_not_waiting_time() {
    // Active before the wait: 100 ms of the 150 ms budget; after the resume 100 ms more,
    // so the run times out 50 ms after it continues, 150 ms of active time in total.
    let env = memory_engine();
    let workflow = Linear::new("timeout", trigger("t"))
        .then(wait("w").with_params(json!({ "kind": "approval", "sleep_ms": 100 })))
        .then(set("b").with_params(json!({ "sleep_ms": 100 })))
        .build();
    let mut workflow = workflow;
    workflow.settings.timeout_ms = 150;
    let began = Instant::now();
    let handle = env.start(&workflow).await;
    let run = handle.run_id;
    loop {
        let state = env.store.load_run(run).await.unwrap().unwrap();
        if state.run.status == RunStatus::Waiting {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let suspension = env.store.list_suspensions(run).await.unwrap().remove(0);
    env.engine
        .resume(suspension.id, ResumeData::Submitted(json!(1)))
        .await
        .unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Failed);
    assert_eq!(result.error.unwrap().error.code, "run_timeout");
    let elapsed = began.elapsed();
    assert!(
        (Duration::from_millis(150)..Duration::from_millis(160)).contains(&elapsed),
        "{elapsed:?}"
    );
    assert_eq!(env.probe.starts("b"), 1);
}

#[tokio::test(start_paused = true)]
async fn parallel_branches_do_not_double_count_active_time() {
    // Two branches run in parallel for 60 ms, one of them then waits. The run was
    // active for 60 ms, not 120: 40 ms of the 100 ms budget are left after the wait.
    let env = memory_engine();
    let mut workflow = ironpipe_core::testkit::WorkflowBuilder::new("parallel")
        .spec(trigger("t"))
        .spec(wait("w").with_params(json!({ "kind": "approval", "sleep_ms": 60 })))
        .spec(set("s").with_params(json!({ "sleep_ms": 60 })))
        .spec(set("b").with_params(json!({ "sleep_ms": 30 })))
        .edge("t", "w")
        .edge("t", "s")
        .edge("w", "b")
        .build();
    workflow.settings.timeout_ms = 100;
    let handle = env.start(&workflow).await;
    let run = handle.run_id;
    loop {
        let state = env.store.load_run(run).await.unwrap().unwrap();
        if state.run.status == RunStatus::Waiting {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let suspension = env.store.list_suspensions(run).await.unwrap().remove(0);
    env.engine
        .resume(suspension.id, ResumeData::Submitted(json!(1)))
        .await
        .unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(
        result.status,
        RunStatus::Success,
        "{:?}",
        result.error.as_ref().map(|e| e.error.code.clone())
    );
    assert_eq!(env.probe.starts("b"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_long_wait_does_not_use_up_the_run_timeout() {
    // 50 ms before the wait and 50 ms after: 100 ms of active time in a 150 ms budget,
    // even after 10 seconds spent waiting.
    let env = memory_engine();
    let mut workflow = Linear::new("waiting", trigger("t"))
        .then(wait("w").with_params(json!({ "kind": "approval", "sleep_ms": 50 })))
        .then(set("b").with_params(json!({ "sleep_ms": 50 })))
        .build();
    workflow.settings.timeout_ms = 150;
    let handle = env.start(&workflow).await;
    let run = handle.run_id;
    loop {
        let state = env.store.load_run(run).await.unwrap().unwrap();
        if state.run.status == RunStatus::Waiting {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    // Ten seconds pass while the run waits.
    tokio::time::sleep(Duration::from_secs(10)).await;
    let suspension = env.store.list_suspensions(run).await.unwrap().remove(0);
    env.engine
        .resume(suspension.id, ResumeData::Submitted(json!(1)))
        .await
        .unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(env.probe.starts("b"), 1);
}

async fn waiting_again(
    fixture: &Fixture,
    engine: &Engine,
) -> (ironpipe_core::RunId, ironpipe_core::RunHandle) {
    let workflow = Linear::new("waits again", trigger("t"))
        .then(wait("w").with_params(json!({
            "kind": "approval",
            "resume_url": true,
            "resume_again_times": 1,
        })))
        .then(set("b"))
        .build();
    let handle = fixture.start(engine, &workflow).await;
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;
    (run, handle)
}

async fn wait_until_suspensions(fixture: &Fixture, run: ironpipe_core::RunId, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if fixture.suspensions(run).await.len() == count {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "suspensions never reached {count}"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test]
async fn a_step_that_waits_again_does_not_replay_its_old_claim_after_a_restart() {
    let fixture = Fixture::new().await;
    let run = {
        let engine = fixture.engine();
        let (run, handle) = waiting_again(&fixture, &engine).await;
        let first = fixture.suspensions(run).await.remove(0);
        engine
            .resume(first.id, ResumeData::Submitted(json!(1)))
            .await
            .unwrap();
        // The resumed step waits again; the run sleeps with two suspensions: the old
        // one claimed with its answer, and the new one waiting.
        wait_until_suspensions(&fixture, run, 2).await;
        fixture.wait_status(run, RunStatus::Waiting).await;
        assert_eq!(fixture.probe.resumes("w"), 1);
        drop(handle);
        run
    };
    let engine = fixture.engine();
    engine.recover().await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    // The old claim was not replayed.
    assert_eq!(fixture.probe.resumes("w"), 1);
    let state = fixture.state(run).await;
    assert_eq!(state.run.status, RunStatus::Waiting);
    let suspensions = fixture.suspensions(run).await;
    let current = suspensions
        .iter()
        .find(|s| s.claimed_at.is_none())
        .expect("the new wait is still unclaimed");
    engine
        .resume(current.id, ResumeData::Submitted(json!(2)))
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.status(run).await != Some(RunStatus::Success) {
        assert!(
            Instant::now() < deadline,
            "status {:?}",
            fixture.status(run).await
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(fixture.probe.resumes("w"), 2);
    let state = fixture.state(run).await;
    let w = state.steps.iter().find(|s| s.node_id == "w").unwrap();
    assert_eq!(
        w.output.as_ref().unwrap()["main"][0].json["submitted"],
        json!(2),
        "the newest answer was used"
    );
    assert_eq!(step_status(&state, "b"), Some(StepStatus::Success));
}

#[tokio::test]
async fn a_step_cut_off_mid_second_resume_uses_its_latest_wait() {
    let fixture = Fixture::new().await;
    let run = {
        let engine = fixture.engine();
        let (run, handle) = waiting_again(&fixture, &engine).await;
        let first = fixture.suspensions(run).await.remove(0);
        engine
            .resume(first.id, ResumeData::Submitted(json!(1)))
            .await
            .unwrap();
        wait_until_suspensions(&fixture, run, 2).await;
        fixture.wait_status(run, RunStatus::Waiting).await;
        assert_eq!(fixture.probe.resumes("w"), 1);
        drop(handle);
        run
    };
    let suspensions = fixture.suspensions(run).await;
    let second = suspensions
        .iter()
        .find(|s| s.claimed_at.is_none())
        .unwrap()
        .clone();
    // The second wait is claimed, the resumed attempt starts and crashes mid-way.
    fixture
        .store
        .claim(
            &ClaimKey::Id(second.id),
            ResumeData::Submitted(json!(2)),
            fixture.clock.now(),
        )
        .await
        .unwrap();
    let mut state: RunState = fixture.state(run).await;
    let w = state.steps.iter_mut().find(|s| s.node_id == "w").unwrap();
    w.status = StepStatus::Running;
    fixture.store.save_step(run, w.clone()).await.unwrap();
    fixture
        .store
        .set_run_status(run, RunStatus::Running, None, fixture.clock.now())
        .await
        .unwrap();

    let engine = fixture.engine();
    engine.recover().await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.status(run).await != Some(RunStatus::Success) {
        assert!(
            Instant::now() < deadline,
            "status {:?}",
            fixture.status(run).await
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(fixture.probe.resumes("w"), 2);
    let state = fixture.state(run).await;
    let w = state.steps.iter().find(|s| s.node_id == "w").unwrap();
    assert_eq!(
        w.output.as_ref().unwrap()["main"][0].json["submitted"],
        json!(2)
    );
    assert_eq!(step_status(&state, "b"), Some(StepStatus::Success));
}

#[tokio::test]
async fn a_cancelled_child_wakes_its_parent_as_cancelled() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let child = Linear::new("child", workflow_trigger("call"))
        .then(wait("cw").with_params(json!({ "kind": "approval" })))
        .build();
    let (child_id, _) = fixture.publish(&child).await;
    let parent = Linear::new("parent", trigger("t"))
        .then(run_workflow("call", child_id, true))
        .then(set("after"))
        .build();
    let handle = fixture.start(&engine, &parent).await;
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;
    let child_run = children(&fixture, run).await.remove(0).id;
    fixture.wait_status(child_run, RunStatus::Waiting).await;
    engine.cancel(child_run).await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), handle.result)
        .await
        .expect("the parent did not wake")
        .unwrap();
    assert_eq!(result.status, RunStatus::Failed);
    let error = result.error.unwrap();
    assert_eq!(error.error.code, "child_cancelled");
    let state = fixture.state(child_run).await;
    assert_eq!(state.run.status, RunStatus::Cancelled);
    assert_eq!(step_status(&fixture.state(run).await, "after"), None);
    let _ = (EngineError::ShuttingDown, run_workflow);
}
