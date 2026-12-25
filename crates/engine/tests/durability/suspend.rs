//! Suspending a step, letting other branches continue, and resuming it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use chrono::{TimeDelta, Utc};
use ironpipe_core::{
    Clock, EngineError, ResumeData, RunEventKind, RunLauncher, RunStatus, StepStatus, SuspendKind,
    store::{ClaimKey, SuspensionStore, WorkflowStore},
};
use ironpipe_engine::Engine;
use serde_json::json;
use tokio::time::Instant;

use crate::harness::{Fixture, Linear, resume_token, set, step_status, trail, trigger, wait};

fn wait_workflow() -> ironpipe_core::Workflow {
    Linear::new("waiting", trigger("t"))
        .then(set("a").with_params(json!({ "set": { "before": 1 } })))
        .then(wait("w").with_params(json!({ "kind": "approval", "resume_url": true })))
        .then(set("b").with_params(json!({ "set": { "after": 2 } })))
        .build()
}

#[tokio::test]
async fn a_suspended_run_saves_its_state_releases_memory_and_resumes_in_place() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let workflow = wait_workflow();
    let handle = fixture.start(&engine, &workflow).await;
    let run = handle.run_id;
    let mut events = engine.subscribe(run);
    fixture.wait_status(run, RunStatus::Waiting).await;

    let state = fixture.state(run).await;
    assert_eq!(step_status(&state, "a"), Some(StepStatus::Success));
    assert_eq!(step_status(&state, "w"), Some(StepStatus::Waiting));
    assert_eq!(
        step_status(&state, "b"),
        None,
        "the step after the wait did not run"
    );
    let suspensions = fixture.suspensions(run).await;
    assert_eq!(suspensions.len(), 1);
    let suspension = &suspensions[0];
    assert_eq!(
        (suspension.node_id.as_str(), suspension.kind),
        ("w", SuspendKind::Approval)
    );
    assert!(suspension.wake_at.is_none());
    assert!(suspension.claimed_at.is_none());
    // Only the hash is stored: 32 bytes, and the token text is not in it.
    let token = resume_token(&state, "w").expect("the step logged its link");
    assert_eq!(token.len(), 64);
    let hash = suspension.token_hash.as_ref().unwrap();
    assert_eq!(hash.0.len(), 32);
    assert_ne!(hash.0.as_slice(), token.as_bytes());
    let found = fixture
        .store
        .find_suspension(&ClaimKey::Token(Engine::hash_resume_token(&token)))
        .await
        .unwrap()
        .expect("the token finds its suspension");
    assert_eq!(found.id, suspension.id);

    // Resume it; the run continues from the saved input of the wait step.
    engine
        .resume(suspension.id, ResumeData::Submitted(json!({ "ok": true })))
        .await
        .unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(trail(&result), ["t", "a", "w", "b"]);
    let out = &result.output[0].json;
    assert_eq!(out["before"], json!(1));
    assert_eq!(out["resumed"], json!("submitted"));
    assert_eq!(out["submitted"], json!({ "ok": true }));
    assert_eq!(out["after"], json!(2));
    let state = fixture.state(run).await;
    assert_eq!(state.run.status, RunStatus::Success);
    assert_eq!(step_status(&state, "w"), Some(StepStatus::Success));
    // A subscriber sees the events of the resumed run and then the stream closes.
    let mut finished = false;
    while let Ok(event) = events.try_recv() {
        if matches!(event.kind, RunEventKind::RunFinished { .. }) {
            finished = true;
        }
    }
    assert!(finished, "the subscriber saw run_finished");
}

#[tokio::test]
async fn a_waiting_run_does_not_hold_a_run_slot() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine_with_config(ironpipe_engine::EngineConfig {
        max_concurrent_runs: 1,
    });
    let waiting = fixture.start(&engine, &wait_workflow()).await;
    fixture
        .wait_status(waiting.run_id, RunStatus::Waiting)
        .await;

    // The only slot is free while the first run waits.
    let other = fixture
        .start(
            &engine,
            &Linear::new("other", trigger("t")).then(set("s")).build(),
        )
        .await;
    let result = other.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);

    let suspension = fixture.suspensions(waiting.run_id).await.remove(0);
    engine
        .resume(suspension.id, ResumeData::Timer)
        .await
        .unwrap();
    assert_eq!(waiting.result.await.unwrap().status, RunStatus::Success);
}

#[tokio::test]
async fn another_branch_runs_while_one_branch_waits_and_the_run_waits_only_at_the_end() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let workflow = ironpipe_core::testkit::WorkflowBuilder::new("branches")
        .spec(trigger("t"))
        .spec(wait("w").with_params(json!({ "kind": "approval" })))
        .spec(set("slow").with_params(json!({ "gate": "go" })))
        .edge("t", "w")
        .edge("t", "slow")
        .build();
    let handle = fixture.start(&engine, &workflow).await;
    let run = handle.run_id;
    let events = engine.subscribe(run);

    // The wait suspends, but the slow branch is still running, so the run is running.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let state = fixture.state(run).await;
        if step_status(&state, "w") == Some(StepStatus::Waiting)
            && step_status(&state, "slow") == Some(StepStatus::Running)
        {
            assert_eq!(state.run.status, RunStatus::Running);
            break;
        }
        assert!(Instant::now() < deadline, "the wait never suspended");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }

    // When the slow branch ends, nothing else can run, so the run waits.
    fixture.probe.gate("go").add_permits(1);
    fixture.wait_status(run, RunStatus::Waiting).await;
    let state = fixture.state(run).await;
    assert_eq!(step_status(&state, "slow"), Some(StepStatus::Success));
    assert_eq!(step_status(&state, "w"), Some(StepStatus::Waiting));
    let kinds = crate::harness::drain_events(events);
    assert_eq!(
        kinds
            .iter()
            .filter(|kind| matches!(kind, RunEventKind::RunWaiting))
            .count(),
        1,
        "the run announced waiting once, after the last branch"
    );
    let suspension = fixture.suspensions(run).await.remove(0);
    engine
        .resume(suspension.id, ResumeData::Timer)
        .await
        .unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(
        step_status(&fixture.state(run).await, "w"),
        Some(StepStatus::Success)
    );
}

#[tokio::test]
async fn a_resumed_branch_continues_while_another_branch_still_runs() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let workflow = ironpipe_core::testkit::WorkflowBuilder::new("branches")
        .spec(trigger("t"))
        .spec(wait("w").with_params(json!({ "kind": "approval" })))
        .spec(set("slow").with_params(json!({ "gate": "go" })))
        .spec(set("after_slow"))
        .edge("t", "w")
        .edge("t", "slow")
        .edge("slow", "after_slow")
        .build();
    let handle = fixture.start(&engine, &workflow).await;
    let run = handle.run_id;
    let deadline = Instant::now() + Duration::from_secs(5);
    let suspension = loop {
        if let Some(suspension) = fixture
            .suspensions(run)
            .await
            .into_iter()
            .find(|s| s.node_id == "w")
        {
            break suspension;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    };
    // The slow branch is still running; the resumed branch does not wait for it.
    engine
        .resume(suspension.id, ResumeData::Submitted(json!("go")))
        .await
        .unwrap();
    loop {
        let state = fixture.state(run).await;
        if step_status(&state, "w") == Some(StepStatus::Success) {
            assert_eq!(state.run.status, RunStatus::Running);
            assert_eq!(step_status(&state, "slow"), Some(StepStatus::Running));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the resumed branch waited for the slow one"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    fixture.probe.gate("go").add_permits(1);
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(
        step_status(&fixture.state(run).await, "after_slow"),
        Some(StepStatus::Success)
    );
}

#[tokio::test]
async fn resuming_cancelled_or_unknown_waits_is_refused() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let handle = fixture.start(&engine, &wait_workflow()).await;
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;
    let suspension = fixture.suspensions(run).await.remove(0);
    engine.cancel(run).await.unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Cancelled);

    let error = engine
        .resume(suspension.id, ResumeData::Timer)
        .await
        .unwrap_err();
    assert!(matches!(error, EngineError::Conflict(_)), "{error:?}");
    assert_eq!(fixture.state(run).await.run.status, RunStatus::Cancelled);
    assert_eq!(fixture.probe.resumes("w"), 0);

    let unknown = ironpipe_core::SuspensionId::new();
    assert!(matches!(
        engine.resume(unknown, ResumeData::Timer).await,
        Err(EngineError::NotFound(_))
    ));
}

#[tokio::test]
async fn wake_times_are_stored_and_due_waits_are_listed() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let wake = fixture.clock.now() + TimeDelta::seconds(60);
    let workflow = Linear::new("timer", trigger("t"))
        .then(wait("w").with_params(json!({
            "kind": "timer",
            "wake_at_ms": wake.timestamp_millis(),
        })))
        .then(set("b"))
        .build();
    let handle = fixture.start(&engine, &workflow).await;
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;
    let suspension = fixture.suspensions(run).await.remove(0);
    assert_eq!(suspension.kind, SuspendKind::Timer);
    assert_eq!(suspension.wake_at, Some(truncated(wake)));
    assert_eq!(
        fixture.store.next_wake_at().await.unwrap(),
        Some(truncated(wake))
    );
    assert!(
        fixture
            .store
            .list_due(wake - TimeDelta::seconds(1), 10)
            .await
            .unwrap()
            .is_empty()
    );
    let due = fixture.store.list_due(wake, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    engine.resume(due[0].id, ResumeData::Timer).await.unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(result.output[0].json["resumed"], json!("timer"));
    assert_eq!(trail(&result), ["t", "w", "b"]);
}

/// Stored times keep milliseconds.
fn truncated(time: chrono::DateTime<Utc>) -> chrono::DateTime<Utc> {
    chrono::DateTime::from_timestamp_millis(time.timestamp_millis()).unwrap()
}

#[tokio::test]
async fn resume_links_start_with_the_public_url() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    engine.set_public_url("https://bot.example.test/");
    let workflow = Linear::new("link", trigger("t"))
        .then(wait("w").with_params(json!({ "kind": "approval", "resume_url": true })))
        .build();
    let handle = fixture.start(&engine, &workflow).await;
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;
    let state = fixture.state(run).await;
    let step = state.steps.iter().find(|s| s.node_id == "w").unwrap();
    let url = step
        .logs
        .iter()
        .find_map(|entry| entry.message.strip_prefix("resume link "))
        .unwrap();
    assert!(url.starts_with("https://bot.example.test/resume/"), "{url}");
    let token = url.rsplit('/').next().unwrap();
    assert_eq!(token.len(), 64);
    // The default base URL is used until another is set.
    let fixture2 = Fixture::new().await;
    let engine2 = fixture2.engine();
    let handle2 = fixture2.start(&engine2, &workflow).await;
    fixture2
        .wait_status(handle2.run_id, RunStatus::Waiting)
        .await;
    let state2 = fixture2.state(handle2.run_id).await;
    let url2 = resume_token(&state2, "w").unwrap();
    assert_eq!(url2.len(), 64);
}

#[tokio::test]
async fn a_resumed_run_uses_its_own_saved_definition() {
    let fixture = Fixture::new().await;
    let engine = fixture.engine();
    let original = wait_workflow();
    let workflow_id = fixture.create_workflow(&original).await;
    let handle = engine
        .start(fixture.request(workflow_id, &original, "t"))
        .await
        .unwrap();
    let run = handle.run_id;
    fixture.wait_status(run, RunStatus::Waiting).await;

    // The draft changes and a new version is published while the run waits.
    let changed = Linear::new("changed", trigger("t"))
        .then(set("different"))
        .build();
    let record = fixture
        .store
        .get_workflow(workflow_id)
        .await
        .unwrap()
        .unwrap();
    fixture
        .store
        .save_draft(workflow_id, record.revision, changed, fixture.clock.now())
        .await
        .unwrap();
    let suspension = fixture.suspensions(run).await.remove(0);
    engine
        .resume(suspension.id, ResumeData::Submitted(json!(1)))
        .await
        .unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(
        trail(&result),
        ["t", "a", "w", "b"],
        "the run kept its own definition"
    );
}
