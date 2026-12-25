//! Stopping the engine at every save point and checking the run after a restart.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use ironpipe_core::async_trait;
use ironpipe_core::{
    ResumeData, RunLauncher, RunStatus, StepStatus,
    store::{RunFilter, RunStore},
};
use ironpipe_engine::{Engine, EngineConfig};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::harness::{
    CrashStore, Fixture, Kind, Linear, Probe, TestNode, set, step_status, trail, trigger, wait,
};
use ironpipe_core::NodeRegistry;

fn durable_workflow() -> ironpipe_core::Workflow {
    Linear::new("durable", trigger("t"))
        .then(set("a").with_params(json!({ "set": { "a": 1 } })))
        .then(wait("w").with_params(json!({
            "kind": "timer",
            "wake_at_ms": 1_767_225_600_000i64 + 60_000,
        })))
        .then(set("b").with_params(json!({ "set": { "b": 2 } })))
        .build()
}

fn engine_on(
    fixture: &Fixture,
    probe: Arc<Probe>,
    store: Arc<dyn ironpipe_core::store::Store>,
) -> Engine {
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
            store,
            script: Arc::new(ironpipe_core::testkit::FakeScriptEngine::new()),
            registry: Arc::new(registry),
            credentials: Arc::new(NoCredentials),
            http: reqwest::Client::new(),
        },
        EngineConfig::default(),
    )
}

/// A run of `durable_workflow` on the raw store that finishes; returns the number of
/// writes it made and its result.
async fn baseline(
    fixture: &Fixture,
    workflow_id: ironpipe_core::WorkflowId,
    workflow: &ironpipe_core::Workflow,
) -> (usize, Value) {
    let probe = Arc::new(Probe::default());
    let crash = Arc::new(CrashStore {
        inner: Arc::clone(&fixture.store),
        limit: usize::MAX,
        writes: AtomicUsize::new(0),
        delay_suspension_for_run: Mutex::new(None),
        delay_save_step: Mutex::new(None),
    });
    let engine = engine_on(fixture, Arc::clone(&probe), crash.clone());
    let handle = engine
        .start(fixture.request(workflow_id, workflow, "t"))
        .await
        .unwrap();
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;
    let suspension = fixture.suspensions(run).await.remove(0);
    let result = {
        // Resume through the engine that counts writes.
        engine
            .resume(suspension.id, ResumeData::Timer)
            .await
            .unwrap();
        handle.result.await.unwrap()
    };
    assert_eq!(result.status, RunStatus::Success);
    let writes = crash.writes.load(Ordering::SeqCst);
    (writes, Value::Object(result.output[0].json.clone()))
}

#[tokio::test]
async fn stopping_the_engine_at_every_save_point_recovers_to_the_same_result() {
    let fixture = Fixture::new().await;
    let workflow = durable_workflow();
    let workflow_id = fixture.create_workflow(&workflow).await;
    // A first engine with a counted but unlimited store tells us how many writes a
    // complete run makes; one of those is the baseline.
    let (total_writes, expected) = {
        let probe = Arc::new(Probe::default());
        let crash = Arc::new(CrashStore {
            inner: Arc::clone(&fixture.store),
            limit: usize::MAX,
            writes: AtomicUsize::new(0),
            delay_suspension_for_run: Mutex::new(None),
            delay_save_step: Mutex::new(None),
        });
        let engine = engine_on(&fixture, Arc::clone(&probe), crash.clone());
        let handle = engine
            .start(fixture.request(workflow_id, &workflow, "t"))
            .await
            .unwrap();
        let run = handle.run_id;
        fixture.wait_status(run, RunStatus::Waiting).await;
        let suspension = fixture.suspensions(run).await.remove(0);
        engine
            .resume(suspension.id, ResumeData::Timer)
            .await
            .unwrap();
        let result = handle.result.await.unwrap();
        assert_eq!(result.status, RunStatus::Success);
        (
            crash.writes.load(Ordering::SeqCst),
            Value::Object(result.output[0].json.clone()),
        )
    };
    assert!(total_writes >= 10, "the run made {total_writes} writes");
    // Sanity: the baseline result of the helper matches too.
    let (same_writes, again) = baseline(&fixture, workflow_id, &workflow).await;
    assert_eq!(same_writes, total_writes);
    assert_eq!(again, expected);

    for stop_after in 0..total_writes {
        let probe_a = Arc::new(Probe::default());
        let crash = Arc::new(CrashStore {
            inner: Arc::clone(&fixture.store),
            limit: stop_after,
            writes: AtomicUsize::new(0),
            delay_suspension_for_run: Mutex::new(None),
            delay_save_step: Mutex::new(None),
        });
        let engine_a = engine_on(&fixture, Arc::clone(&probe_a), crash.clone());
        let request = fixture.request(workflow_id, &workflow, "t");
        let run = request.run_id;
        let started = engine_a.start(request).await;
        if started.is_ok() {
            // Let the writes run up to the crash point.
            let deadline = Instant::now() + Duration::from_secs(5);
            while crash.writes.load(Ordering::SeqCst) < stop_after
                && fixture.status(run).await != Some(RunStatus::Success)
                && fixture.status(run).await != Some(RunStatus::Waiting)
            {
                assert!(
                    Instant::now() < deadline,
                    "stop_after={stop_after} never reached the crash point"
                );
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            // Give the task a moment to reach its next refused call.
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        drop(started);
        engine_a.shutdown();
        drop(engine_a);

        // A new engine on the same database, as after a process restart.
        let probe_b = Arc::new(Probe::default());
        let engine_b = engine_on(&fixture, Arc::clone(&probe_b), fixture.store.clone());
        engine_b.recover().await.unwrap();
        assert_eq!(
            fixture.status(run).await.is_some(),
            stop_after > 0,
            "stop_after={stop_after}: a run exists once its first write happened"
        );
        if stop_after == 0 {
            continue;
        }

        // Drive it to the end: wake any timer wait the crash left unclaimed.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let state = fixture.state(run).await;
            if state.run.status.is_terminal() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "stop_after={stop_after}: the run stuck at {:?}",
                state.run.status
            );
            if state.run.status == RunStatus::Waiting {
                for suspension in fixture.suspensions(run).await {
                    if suspension.claimed_at.is_none() && suspension.cancelled_at.is_none() {
                        let _ = engine_b.resume(suspension.id, ResumeData::Timer).await;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let state = fixture.state(run).await;
        assert_eq!(
            state.run.status,
            RunStatus::Success,
            "stop_after={stop_after}"
        );
        assert_eq!(step_status(&state, "w"), Some(StepStatus::Success));
        let output = Value::Object(
            state
                .steps
                .iter()
                .find(|s| s.node_id == "b")
                .unwrap()
                .output
                .as_ref()
                .unwrap()["main"][0]
                .json
                .clone(),
        );
        assert_eq!(output, expected, "stop_after={stop_after}");
    }
}

#[tokio::test]
async fn the_crash_helpers_count_only_successful_writes() {
    let fixture = Fixture::new().await;
    let workflow = Linear::new("plain", trigger("t")).then(set("a")).build();
    let workflow_id = fixture.create_workflow(&workflow).await;
    let probe_a = Arc::new(Probe::default());
    let crash = Arc::new(CrashStore {
        inner: Arc::clone(&fixture.store),
        limit: 3,
        writes: AtomicUsize::new(0),
        delay_suspension_for_run: Mutex::new(None),
        delay_save_step: Mutex::new(None),
    });
    let engine_a = engine_on(&fixture, Arc::clone(&probe_a), crash.clone());
    let request = fixture.request(workflow_id, &workflow, "t");
    let run = request.run_id;
    let handle = engine_a.start(request).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while crash.writes.load(Ordering::SeqCst) < 3 {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert_eq!(crash.writes.load(Ordering::SeqCst), 3);
    drop(handle);
    drop(engine_a);
    let state = fixture.state(run).await;
    assert_eq!(state.run.status, RunStatus::Running);
    // Step `t` is saved as running (write 3); `a` never started.
    assert_eq!(step_status(&state, "t"), Some(StepStatus::Running));
    assert_eq!(step_status(&state, "a"), None);

    // The same store can still be read by a new engine, which finishes the run after
    // recovering it. `t` is a safe step, so it runs again.
    let engine_b = engine_on(&fixture, Arc::new(Probe::default()), fixture.store.clone());
    engine_b.recover().await.unwrap();
    // The trigger step is safe to repeat, so the run continues to success.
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
    assert_eq!(
        trail(&ironpipe_core::RunResult {
            status: state.run.status,
            output: state
                .steps
                .iter()
                .find(|s| s.node_id == "a")
                .and_then(|s| s.output.as_ref())
                .map(|output| output.values().flatten().cloned().collect())
                .unwrap_or_default(),
            error: None,
        }),
        ["t", "a"]
    );
    let all = fixture
        .store
        .list_runs(&RunFilter {
            limit: 10,
            ..RunFilter::default()
        })
        .await
        .unwrap();
    assert!(!all.runs.is_empty());
}
