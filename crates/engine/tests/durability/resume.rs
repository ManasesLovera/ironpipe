//! Resuming: single use, concurrent resumes, and races with cancel and timeout.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use ironpipe_core::{EngineError, ResumeData, RunLauncher, RunStatus, StepStatus, SuspensionId};
use ironpipe_engine::Engine;
use serde_json::json;
use tokio::{sync::Barrier, time::Instant};

use crate::harness::{Fixture, Linear, set, step_status, trail, trigger, wait};

async fn waiting_run(
    fixture: &Fixture,
    engine: &Engine,
) -> (ironpipe_core::RunId, ironpipe_core::RunHandle) {
    let workflow = Linear::new("waiting", trigger("t"))
        .then(wait("w").with_params(json!({ "kind": "approval", "resume_url": true })))
        .then(set("b").with_params(json!({ "set": { "after": true } })))
        .build();
    let handle = fixture.start(engine, &workflow).await;
    fixture.wait_status(handle.run_id, RunStatus::Waiting).await;
    (handle.run_id, handle)
}

#[tokio::test]
async fn one_hundred_concurrent_resumes_continue_the_run_once() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let (run, handle) = waiting_run(&fixture, &engine).await;
    let suspension: SuspensionId = fixture.suspensions(run).await.remove(0).id;

    let barrier = std::sync::Arc::new(Barrier::new(100));
    let mut tasks = Vec::new();
    for i in 0..100 {
        let engine = engine.clone();
        let barrier = std::sync::Arc::clone(&barrier);
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            engine
                .resume(suspension, ResumeData::Submitted(json!({ "racer": i })))
                .await
        }));
    }
    let mut winners = 0;
    let mut conflicts = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(()) => winners += 1,
            Err(EngineError::Conflict(_)) => conflicts += 1,
            Err(other) => panic!("unexpected error {other:?}"),
        }
    }
    assert_eq!(winners, 1, "exactly one resume won");
    assert_eq!(conflicts, 99);
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(fixture.probe.resumes("w"), 1, "the resumed step ran once");
    assert_eq!(fixture.probe.starts("b"), 1, "the rest of the run ran once");
    let racer = result.output[0].json["submitted"]["racer"].clone();
    assert!(
        (0..100).any(|i| json!(i) == racer),
        "the winner's data was applied"
    );
    let state = fixture.state(run).await;
    assert_eq!(state.run.status, RunStatus::Success);
}

#[tokio::test]
async fn resume_and_cancel_race_with_one_winner() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    for round in 0..25 {
        let (run, handle) = waiting_run(&fixture, &engine).await;
        let suspension = fixture.suspensions(run).await.remove(0).id;
        let barrier = std::sync::Arc::new(Barrier::new(2));
        let r = {
            let engine = engine.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            tokio::spawn(async move {
                barrier.wait().await;
                engine
                    .resume(suspension, ResumeData::Submitted(json!(round)))
                    .await
            })
        };
        let c = {
            let engine = engine.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            tokio::spawn(async move {
                barrier.wait().await;
                engine.cancel(run).await
            })
        };
        let resume = r.await.unwrap();
        let cancel = c.await.unwrap();
        let result = handle.result.await.unwrap();
        let state = fixture.state(run).await;
        match (&resume, &cancel) {
            (Ok(()), Ok(())) | (Ok(()), Err(_)) => {
                // The resume was accepted; the run ends either way, but cancelled only
                // when cancel was accepted too.
                assert!(
                    matches!(result.status, RunStatus::Success | RunStatus::Cancelled),
                    "{result:?}"
                );
            }
            (Err(_), Ok(())) => {}
            (Err(EngineError::Conflict(_)), Err(EngineError::Conflict(_))) => {
                // Both refused: the wait must already have been claimed or the run ended.
                assert_eq!(result.status, RunStatus::Cancelled);
            }
            other => panic!("unexpected race outcome {other:?}"),
        }
        // The run's status is one of the two terminal outcomes and steps agree with it.
        assert_eq!(state.run.status, result.status);
        if result.status == RunStatus::Success {
            assert!(resume.is_ok(), "only a claimed resume can succeed");
            assert!(
                matches!(cancel, Err(EngineError::Conflict(_))),
                "a successful run was not cancelled: {cancel:?}"
            );
        }
        if result.status == RunStatus::Cancelled {
            assert_eq!(step_status(&state, "b"), None);
        }
        assert!(fixture.probe.resumes("w") <= 1);
        assert!(fixture.probe.starts("b") <= 1);
    }
}

#[tokio::test]
async fn resume_and_timeout_race_with_one_winner() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    for round in 0..25 {
        let (run, handle) = waiting_run(&fixture, &engine).await;
        let suspension = fixture.suspensions(run).await.remove(0).id;
        let resumes_before = fixture.probe.resumes("w");
        let barrier = std::sync::Arc::new(Barrier::new(2));
        let submitted = {
            let engine = engine.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            tokio::spawn(async move {
                barrier.wait().await;
                engine
                    .resume(suspension, ResumeData::Submitted(json!(round)))
                    .await
            })
        };
        let timed_out = {
            let engine = engine.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            tokio::spawn(async move {
                barrier.wait().await;
                engine.resume(suspension, ResumeData::TimedOut).await
            })
        };
        let a = submitted.await.unwrap();
        let b = timed_out.await.unwrap();
        assert_eq!(
            usize::from(a.is_ok()) + usize::from(b.is_ok()),
            1,
            "exactly one of the submit and the timeout wins: {a:?} {b:?}"
        );
        let result = handle.result.await.unwrap();
        assert_eq!(result.status, RunStatus::Success);
        assert_eq!(fixture.probe.resumes("w") - resumes_before, 1);
        let resumed = result.output[0].json["resumed"].clone();
        if a.is_ok() {
            assert_eq!(resumed, json!("submitted"));
        } else {
            assert_eq!(resumed, json!("timeout"));
        }
    }
}

#[tokio::test]
async fn cancelling_while_a_step_runs_wins_over_a_later_resume() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let workflow = Linear::new("slow", trigger("t"))
        .then(wait("w").with_params(json!({ "kind": "approval" })))
        .then(set("b"))
        .build();
    let handle = fixture.start(&engine, &workflow).await;
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;
    let suspension = fixture.suspensions(run).await.remove(0).id;
    engine.cancel(run).await.unwrap();
    assert_eq!(handle.result.await.unwrap().status, RunStatus::Cancelled);
    let error = engine
        .resume(suspension, ResumeData::Timer)
        .await
        .unwrap_err();
    assert!(matches!(error, EngineError::Conflict(_)), "{error:?}");
    assert_eq!(fixture.probe.resumes("w"), 0);
    // Cancelled on the store too.
    let state = fixture.state(run).await;
    assert_eq!(state.run.status, RunStatus::Cancelled);
    assert_eq!(step_status(&state, "w"), Some(StepStatus::Cancelled));
}

#[tokio::test]
async fn timeout_resumes_through_the_timeout_data_and_runs_the_following_steps() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let workflow = Linear::new("timeout", trigger("t"))
        .then(wait("w").with_params(json!({ "kind": "webhook" })))
        .then(set("b"))
        .build();
    let handle = fixture.start(&engine, &workflow).await;
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;
    let suspension = fixture.suspensions(run).await.remove(0);
    engine
        .resume(suspension.id, ResumeData::TimedOut)
        .await
        .unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(result.output[0].json["resumed"], json!("timeout"));
    assert_eq!(trail(&result), ["t", "w", "b"]);
}

#[tokio::test]
async fn a_step_can_suspend_again_after_a_resume() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    // The test Wait step suspends every time it runs; a resume that makes it run the
    // step again is simulated by a second wait in the graph.
    let workflow = Linear::new("two waits", trigger("t"))
        .then(wait("w1").with_params(json!({ "kind": "approval" })))
        .then(wait("w2").with_params(json!({ "kind": "approval" })))
        .then(set("b"))
        .build();
    let handle = fixture.start(&engine, &workflow).await;
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;
    let first = fixture.suspensions(run).await.remove(0);
    assert_eq!(first.node_id, "w1");
    engine
        .resume(first.id, ResumeData::Submitted(json!(1)))
        .await
        .unwrap();
    // The second wait suspends and the run waits again.
    let deadline = Instant::now() + Duration::from_secs(5);
    let second = loop {
        if let Some(second) = fixture
            .suspensions(run)
            .await
            .into_iter()
            .find(|s| s.node_id == "w2")
        {
            break second;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    };
    fixture.wait_status(run, RunStatus::Waiting).await;
    engine
        .resume(second.id, ResumeData::Submitted(json!(2)))
        .await
        .unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(trail(&result), ["t", "w1", "w2", "b"]);
    assert_eq!(fixture.probe.resumes("w1"), 1);
    assert_eq!(fixture.probe.resumes("w2"), 1);
}
