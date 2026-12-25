//! Recovery rules: interrupted steps, claimed waits, queued runs, and waiting runs.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use ironpipe_core::async_trait;
use ironpipe_core::{
    Clock, Item, RunLauncher, RunMode, RunStatus, StepStatus,
    store::{ClaimKey, NewRun, RunFilter, RunStore, SuspensionStore},
};
use ironpipe_engine::{Engine, EngineConfig};
use serde_json::json;
use tokio::time::Instant;

use crate::harness::{
    CrashStore, Fixture, Kind, Linear, Probe, TestNode, http, set, step_status, trail, trigger,
    wait,
};
use ironpipe_core::NodeRegistry;

fn safe_unsafe_workflow() -> ironpipe_core::Workflow {
    Linear::new("safe then unsafe", trigger("t"))
        .then(set("s"))
        .then(http("h"))
        .then(set("z"))
        .build()
}

/// Runs the workflow on an engine whose store stops after `limit` writes.
async fn crash_after(
    fixture: &Fixture,
    engine_probe: Arc<Probe>,
    limit: usize,
) -> (Engine, Arc<CrashStore>) {
    let mut registry = NodeRegistry::new();
    for kind in [
        Kind::Trigger,
        Kind::WorkflowTrigger,
        Kind::Set,
        Kind::Http,
        Kind::Wait,
        Kind::RunWorkflow,
    ] {
        registry.register(TestNode::new(kind, Arc::clone(&engine_probe)));
    }
    let crash = Arc::new(CrashStore {
        inner: Arc::clone(&fixture.store),
        limit,
        writes: AtomicUsize::new(0),
        delay_suspension_for_run: Mutex::new(None),
        delay_save_step: Mutex::new(None),
    });
    let clock = fixture.clock.clone();
    struct NoCredentials;
    #[async_trait]
    impl ironpipe_core::CredentialResolver for NoCredentials {
        async fn get(
            &self,
            id: &str,
        ) -> Result<ironpipe_core::Credential, ironpipe_core::CredentialError> {
            Err(ironpipe_core::CredentialError::NotFound(id.to_owned()))
        }
    }
    let engine = Engine::new(
        ironpipe_engine::EngineDeps {
            clock,
            store: crash.clone(),
            script: Arc::new(ironpipe_core::testkit::FakeScriptEngine::new()),
            registry: Arc::new(registry),
            credentials: Arc::new(NoCredentials),
            http: reqwest::Client::new(),
        },
        EngineConfig::default(),
    );
    (engine, crash)
}

async fn wait_until(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < deadline, "condition never became true");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test]
async fn an_interrupted_http_step_is_not_repeated() {
    let fixture = Fixture::new().await;
    let workflow = safe_unsafe_workflow();
    let workflow_id = fixture.create_workflow(&workflow).await;

    // Writes: 1 create_run, 2 status running, 3 t running, 4 t success, 5 s running,
    // 6 s success, 7 h running. Stop there: the http step was in progress.
    let probe_a = Arc::new(Probe::default());
    let (engine_a, crash) = crash_after(&fixture, Arc::clone(&probe_a), 7).await;
    let handle = engine_a
        .start(fixture.request(workflow_id, &workflow, "t"))
        .await
        .unwrap();
    let run = handle.run_id;
    wait_until(|| crash.writes.load(Ordering::SeqCst) >= 7).await;
    wait_until(|| probe_a.starts("h") >= 1).await;
    drop(handle);
    drop(engine_a);
    let state = fixture.state(run).await;
    assert_eq!(state.run.status, RunStatus::Running);
    assert_eq!(step_status(&state, "s"), Some(StepStatus::Success));
    assert_eq!(step_status(&state, "h"), Some(StepStatus::Running));

    let probe_b = Arc::new(Probe::default());
    let engine_b = test_engine_with_probe(&fixture, Arc::clone(&probe_b));
    engine_b.recover().await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.status(run).await != Some(RunStatus::Failed) {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let state = fixture.state(run).await;
    let error = state.run.error.clone().unwrap();
    assert_eq!(error.node_id.as_deref(), Some("h"));
    assert_eq!(error.error.code, "interrupted");
    let h = state.steps.iter().find(|s| s.node_id == "h").unwrap();
    assert_eq!(h.status, StepStatus::Failed);
    assert_eq!(h.error.as_ref().unwrap().code, "interrupted");
    assert_eq!(step_status(&state, "z"), None);
    assert_eq!(probe_b.starts("h"), 0, "the http step was not run again");
}

#[tokio::test]
async fn an_interrupted_set_step_runs_again() {
    let fixture = Fixture::new().await;
    let workflow = safe_unsafe_workflow();
    let workflow_id = fixture.create_workflow(&workflow).await;

    // Stop right after the safe step's record says it is running (write 5).
    let probe_a = Arc::new(Probe::default());
    let (engine_a, crash) = crash_after(&fixture, Arc::clone(&probe_a), 5).await;
    let handle = engine_a
        .start(fixture.request(workflow_id, &workflow, "t"))
        .await
        .unwrap();
    let run = handle.run_id;
    wait_until(|| crash.writes.load(Ordering::SeqCst) >= 5).await;
    wait_until(|| probe_a.starts("s") >= 1).await;
    drop(handle);
    drop(engine_a);
    let state = fixture.state(run).await;
    assert_eq!(state.run.status, RunStatus::Running);
    assert_eq!(step_status(&state, "s"), Some(StepStatus::Running));

    let probe_b = Arc::new(Probe::default());
    let engine_b = test_engine_with_probe(&fixture, Arc::clone(&probe_b));
    engine_b.recover().await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.status(run).await != Some(RunStatus::Success) {
        assert!(
            Instant::now() < deadline,
            "status {:?}",
            fixture.status(run).await
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(
        probe_b.starts("s"),
        1,
        "the set step ran again after the restart"
    );
    assert_eq!(probe_b.starts("h"), 1);
    let state = fixture.state(run).await;
    assert_eq!(step_status(&state, "s"), Some(StepStatus::Success));
    assert_eq!(step_status(&state, "h"), Some(StepStatus::Success));
}

fn test_engine_with_probe(fixture: &Fixture, probe: Arc<Probe>) -> Engine {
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
    struct NoCredentials;
    #[async_trait]
    impl ironpipe_core::CredentialResolver for NoCredentials {
        async fn get(
            &self,
            id: &str,
        ) -> Result<ironpipe_core::Credential, ironpipe_core::CredentialError> {
            Err(ironpipe_core::CredentialError::NotFound(id.to_owned()))
        }
    }
    Engine::new(
        ironpipe_engine::EngineDeps {
            clock: fixture.clock.clone(),
            store: fixture.store.clone(),
            script: Arc::new(ironpipe_core::testkit::FakeScriptEngine::new()),
            registry: Arc::new(registry),
            credentials: Arc::new(NoCredentials),
            http: reqwest::Client::new(),
        },
        EngineConfig::default(),
    )
}

#[tokio::test]
async fn queued_runs_start_at_recovery() {
    let fixture = Fixture::new().await;
    let workflow = Linear::new("queued", trigger("t"))
        .then(set("a"))
        .then(set("b"))
        .build();
    let workflow_id = fixture.create_workflow(&workflow).await;
    let input: Vec<Item> = vec![Item::new(json!({ "n": 1 }).as_object().unwrap().clone())];
    let request = fixture.request(workflow_id, &workflow, "t");
    let run = request.run_id;
    fixture
        .store
        .create_run(NewRun {
            id: run,
            workflow_id,
            version_id: None,
            definition: workflow,
            trigger_node: "t".into(),
            mode: RunMode::Manual,
            input,
            target_node: None,
            reuse: BTreeMap::new(),
            parent: None,
            dedupe_key: None,
            created_at: fixture.clock.now(),
        })
        .await
        .unwrap();
    assert_eq!(fixture.status(run).await, Some(RunStatus::Queued));

    let engine = fixture.engine();
    engine.recover().await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.status(run).await != Some(RunStatus::Success) {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let state = fixture.state(run).await;
    assert_eq!(step_status(&state, "a"), Some(StepStatus::Success));
    assert_eq!(step_status(&state, "b"), Some(StepStatus::Success));
}

#[tokio::test]
async fn a_waiting_run_stays_waiting_across_a_restart() {
    let fixture = Fixture::new().await;
    let workflow = Linear::new("waiting", trigger("t"))
        .then(wait("w").with_params(json!({ "kind": "approval", "resume_url": true })))
        .then(set("b"))
        .build();
    let run = {
        let engine = fixture.engine();
        let handle = fixture.start(&engine, &workflow).await;
        let run = handle.run_id;
        fixture.wait_status(run, RunStatus::Waiting).await;
        drop(handle);
        run
    };
    let engine = fixture.engine();
    engine.recover().await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let state = fixture.state(run).await;
    assert_eq!(state.run.status, RunStatus::Waiting);
    assert_eq!(step_status(&state, "w"), Some(StepStatus::Waiting));
    let suspensions = fixture.suspensions(run).await;
    assert_eq!(suspensions.len(), 1);
    assert!(suspensions[0].claimed_at.is_none());
    assert!(suspensions[0].cancelled_at.is_none());
    assert_eq!(fixture.probe.resumes("w"), 0);

    // Still resumable after the restart.
    engine
        .resume(
            suspensions[0].id,
            ironpipe_core::ResumeData::Submitted(json!(7)),
        )
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.status(run).await != Some(RunStatus::Success) {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test]
async fn a_claim_saved_before_a_crash_resumes_with_the_saved_data() {
    let fixture = Fixture::new().await;
    let workflow = Linear::new("waiting", trigger("t"))
        .then(wait("w").with_params(json!({ "kind": "approval" })))
        .then(set("b"))
        .build();
    let run = {
        let engine = fixture.engine();
        let handle = fixture.start(&engine, &workflow).await;
        let run = handle.run_id;
        fixture.wait_status(run, RunStatus::Waiting).await;
        drop(handle);
        run
    };
    let suspension = fixture.suspensions(run).await.remove(0);
    // The crash hit between the claim and the resumed attempt.
    let claimed = fixture
        .store
        .claim(
            &ClaimKey::Id(suspension.id),
            ironpipe_core::ResumeData::Submitted(json!({ "saved": true })),
            fixture.clock.now(),
        )
        .await
        .unwrap();
    assert!(matches!(
        claimed,
        ironpipe_core::store::ClaimOutcome::Claimed(_)
    ));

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
    let state = fixture.state(run).await;
    let w = state.steps.iter().find(|s| s.node_id == "w").unwrap();
    assert_eq!(w.status, StepStatus::Success);
    assert_eq!(
        w.output.as_ref().unwrap()["main"][0].json["submitted"],
        json!({ "saved": true })
    );
    assert_eq!(step_status(&state, "b"), Some(StepStatus::Success));
    assert_eq!(fixture.probe.resumes("w"), 1);
}

#[tokio::test]
async fn a_resumed_step_cut_off_mid_resume_continues_with_its_saved_data() {
    let fixture = Fixture::new().await;
    let workflow = Linear::new("waiting", trigger("t"))
        .then(wait("w").with_params(json!({ "kind": "approval" })))
        .then(set("b"))
        .build();
    let workflow_id = fixture.create_workflow(&workflow).await;
    let run = {
        let engine = fixture.engine();
        let handle = engine
            .start(fixture.request(workflow_id, &workflow, "t"))
            .await
            .unwrap();
        let run = handle.run_id;
        fixture.wait_status(run, RunStatus::Waiting).await;
        drop(handle);
        run
    };
    let suspension = fixture.suspensions(run).await.remove(0);
    // Claim it, and mark the step as running, as if the resumed attempt started.
    fixture
        .store
        .claim(
            &ClaimKey::Id(suspension.id),
            ironpipe_core::ResumeData::Submitted(json!({ "mid": 1 })),
            fixture.clock.now(),
        )
        .await
        .unwrap();
    let mut state = fixture.state(run).await;
    let w = state.steps.iter_mut().find(|s| s.node_id == "w").unwrap();
    w.status = StepStatus::Running;
    fixture.store.save_step(run, w.clone()).await.unwrap();
    // The resumed attempt began before the crash.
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
    let state = fixture.state(run).await;
    let w = state.steps.iter().find(|s| s.node_id == "w").unwrap();
    assert_eq!(
        w.output.as_ref().unwrap()["main"][0].json["submitted"],
        json!({ "mid": 1 })
    );
    assert_eq!(fixture.probe.resumes("w"), 1);
    assert_eq!(step_status(&state, "b"), Some(StepStatus::Success));
}

#[tokio::test]
async fn a_crash_between_the_last_step_and_the_end_still_ends_the_run() {
    let fixture = Fixture::new().await;
    let workflow = Linear::new("last", trigger("t")).then(set("a")).build();
    let workflow_id = fixture.create_workflow(&workflow).await;
    // Writes: 1 create, 2 running, 3 t running, 4 t success, 5 a running, 6 a success.
    // Stop before the terminal status (write 7).
    let probe_a = Arc::new(Probe::default());
    let (engine_a, crash) = crash_after(&fixture, Arc::clone(&probe_a), 6).await;
    let handle = engine_a
        .start(fixture.request(workflow_id, &workflow, "t"))
        .await
        .unwrap();
    let run = handle.run_id;
    wait_until(|| crash.writes.load(Ordering::SeqCst) >= 6).await;
    await_probe(&probe_a, "a").await;
    drop(handle);
    drop(engine_a);
    let state = fixture.state(run).await;
    assert_eq!(state.run.status, RunStatus::Running);
    assert_eq!(step_status(&state, "a"), Some(StepStatus::Success));

    let engine = fixture.engine();
    engine.recover().await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.status(run).await != Some(RunStatus::Success) {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let state = fixture.state(run).await;
    assert_eq!(
        trail(&ironpipe_core::RunResult {
            status: state.run.status,
            output: fixture_last_output(&state),
            error: state.run.error.clone(),
        }),
        ["t", "a"]
    );
}

async fn await_probe(probe: &Arc<Probe>, node: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while probe.starts(node) == 0 {
        assert!(Instant::now() < deadline, "the step never started");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    // Give the step a moment to finish its work after its record was saved.
    tokio::time::sleep(Duration::from_millis(5)).await;
}

fn fixture_last_output(state: &ironpipe_core::store::RunState) -> Vec<Item> {
    let mut steps: Vec<_> = state.steps.iter().filter(|s| s.output.is_some()).collect();
    steps.sort_by_key(|s| s.seq);
    steps
        .last()
        .and_then(|s| s.output.as_ref())
        .map(|output| output.values().flatten().cloned().collect())
        .unwrap_or_default()
}

#[tokio::test]
async fn recovery_of_a_failed_step_does_not_continue_the_run() {
    let fixture = Fixture::new().await;
    let workflow = Linear::new("failing", trigger("t"))
        .then(set("boom").with_params(json!({ "fail": {} })))
        .then(set("after"))
        .build();
    let workflow_id = fixture.create_workflow(&workflow).await;
    // Writes: 1 create, 2 running, 3 t running, 4 t success, 5 boom running, 6 boom
    // failed. Stop before the run status becomes failed (write 7).
    let probe_a = Arc::new(Probe::default());
    let (engine_a, crash) = crash_after(&fixture, Arc::clone(&probe_a), 6).await;
    let handle = engine_a
        .start(fixture.request(workflow_id, &workflow, "t"))
        .await
        .unwrap();
    let run = handle.run_id;
    wait_until(|| crash.writes.load(Ordering::SeqCst) >= 6).await;
    drop(handle);
    drop(engine_a);

    let engine = fixture.engine();
    engine.recover().await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.status(run).await != Some(RunStatus::Failed) {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let state = fixture.state(run).await;
    assert_eq!(state.run.error.as_ref().unwrap().error.code, "boom");
    assert_eq!(step_status(&state, "after"), None);
    assert_eq!(probe_a.starts("boom"), 1);
    assert_eq!(
        fixture.probe.starts("boom"),
        0,
        "the failed step did not run again"
    );
}

#[tokio::test]
async fn recovery_leaves_other_runs_alone_and_is_idempotent() {
    let fixture = Fixture::new().await;
    let workflow = Linear::new("plain", trigger("t")).then(set("a")).build();
    let (run, _) = {
        let engine = fixture.engine();
        fixture.run(&engine, &workflow).await
    };
    let engine = fixture.engine();
    engine.recover().await.unwrap();
    engine.recover().await.unwrap();
    assert_eq!(fixture.status(run).await, Some(RunStatus::Success));
    let all = fixture
        .store
        .list_runs(&RunFilter {
            limit: 10,
            ..RunFilter::default()
        })
        .await
        .unwrap();
    assert_eq!(all.runs.len(), 1);
}

#[tokio::test]
async fn shutting_down_refuses_recovery() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    engine.shutdown();
    assert!(matches!(
        engine.recover().await,
        Err(ironpipe_core::EngineError::ShuttingDown)
    ));
}

#[tokio::test]
async fn a_child_and_parent_both_waiting_survive_a_restart_of_engines() {
    // Parent and child both waiting, then the store is reopened from disk by a new
    // engine, as after a real restart.
    let fixture = Fixture::new().await;
    let child_def = Linear::new("child", crate::harness::workflow_trigger("call"))
        .then(wait("cw").with_params(json!({ "kind": "approval" })))
        .then(set("cend"))
        .build();
    let (child_id, _) = fixture.publish(&child_def).await;
    let parent_def = Linear::new("parent", trigger("t"))
        .then(crate::harness::run_workflow("call", child_id, true))
        .then(set("pend"))
        .build();
    let parent_id = fixture.create_workflow(&parent_def).await;
    let run = {
        let engine = fixture.engine();
        let handle = engine
            .start(fixture.request(parent_id, &parent_def, "t"))
            .await
            .unwrap();
        let run = handle.run_id;
        fixture.wait_status(run, RunStatus::Waiting).await;
        drop(handle);
        run
    };
    let child = crate::harness::children(&fixture, run).await.remove(0).id;
    fixture.wait_status(child, RunStatus::Waiting).await;

    // Reopen the same SQLite file with a new engine and recover.
    let path = fixture.store.path().to_path_buf();
    let reopened = Arc::new(ironpipe_store::SqliteStore::open(&path).await.unwrap());
    let engine = fixture.engine_with_store(reopened, EngineConfig::default());
    engine.recover().await.unwrap();
    assert_eq!(fixture.status(run).await, Some(RunStatus::Waiting));
    assert_eq!(fixture.status(child).await, Some(RunStatus::Waiting));

    let child_suspension = fixture
        .suspensions(child)
        .await
        .into_iter()
        .find(|s| s.node_id == "cw")
        .unwrap();
    engine
        .resume(
            child_suspension.id,
            ironpipe_core::ResumeData::Submitted(json!("ok")),
        )
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.status(run).await != Some(RunStatus::Success) {
        assert!(
            Instant::now() < deadline,
            "child {:?} parent {:?}",
            fixture.status(child).await,
            fixture.status(run).await
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(fixture.status(child).await, Some(RunStatus::Success));
    let state = fixture.state(run).await;
    assert_eq!(step_status(&state, "pend"), Some(StepStatus::Success));
}
