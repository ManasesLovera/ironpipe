//! Retries, timeouts, and cancellation, all under paused time.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use ironpipe_core::{
    Backoff, EngineError, RunEventKind, RunLauncher, RunStatus, StepStatus,
    testkit::WorkflowBuilder,
};
use serde_json::json;
use tokio::time::Instant;

use crate::harness::{Harness, status, step, trigger};

fn flaky(
    id: &str,
    params: serde_json::Value,
    attempts: u32,
    delay_ms: u64,
    backoff: Backoff,
) -> ironpipe_core::NodeSpec {
    let mut spec = step(id).with_params(params);
    spec.retry.max_attempts = attempts;
    spec.retry.delay_ms = delay_ms;
    spec.retry.backoff = backoff;
    spec
}

fn single(spec: ironpipe_core::NodeSpec) -> ironpipe_core::Workflow {
    WorkflowBuilder::new("single")
        .spec(trigger("t"))
        .spec(spec)
        .edge("t", "a")
        .build()
}

#[tokio::test(start_paused = true)]
async fn fixed_backoff_waits_between_attempts() {
    let h = Harness::new();
    let params = json!({ "fail": { "times": 2, "retryable": true } });
    let wf = single(flaky("a", params, 3, 1000, Backoff::Fixed));
    let began = Instant::now();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(began.elapsed(), Duration::from_millis(2000));
    let state = h.state(id).await;
    let a = state.steps.iter().find(|s| s.node_id == "a").unwrap();
    assert_eq!(a.attempts, 3);
    assert!(
        a.logs
            .iter()
            .any(|l| l.message.contains("Attempt 1 of 3 failed"))
    );
}

#[tokio::test(start_paused = true)]
async fn exponential_backoff_doubles_the_wait() {
    let h = Harness::new();
    let params = json!({ "fail": { "times": 3, "retryable": true } });
    let wf = single(flaky("a", params, 4, 100, Backoff::Exponential));
    let began = Instant::now();
    let (_, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(began.elapsed(), Duration::from_millis(100 + 200 + 400));
}

#[tokio::test(start_paused = true)]
async fn the_other_side_can_ask_for_a_longer_wait() {
    let h = Harness::new();
    let params = json!({ "fail": { "times": 1, "retryable": true, "retry_after_ms": 5000 } });
    let wf = single(flaky("a", params, 2, 100, Backoff::Fixed));
    let began = Instant::now();
    let (_, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    assert_eq!(began.elapsed(), Duration::from_millis(5000));
}

#[tokio::test(start_paused = true)]
async fn the_last_failed_attempt_applies_on_error() {
    let h = Harness::new();
    let params = json!({ "fail": { "retryable": true } });
    let wf = single(flaky("a", params, 3, 10, Backoff::Fixed));
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Failed);
    assert_eq!(h.probe.attempts("a"), 3);
    assert_eq!(h.state(id).await.steps[1].attempts, 3);
}

#[tokio::test(start_paused = true)]
async fn errors_that_are_not_retryable_are_not_retried() {
    let h = Harness::new();
    let wf = single(flaky("a", json!({ "fail": {} }), 5, 10, Backoff::Fixed));
    let (_, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Failed);
    assert_eq!(h.probe.attempts("a"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_step_that_runs_out_of_time_fails_and_is_not_retried() {
    let h = Harness::new();
    let mut spec = flaky("a", json!({ "sleep_ms": 10_000 }), 3, 10, Backoff::Fixed);
    spec.timeout_ms = 1000;
    let began = Instant::now();
    let (id, result) = h.run(&single(spec)).await;
    assert_eq!(result.status, RunStatus::Failed);
    assert_eq!(result.error.unwrap().error.code, "timeout");
    assert_eq!(began.elapsed(), Duration::from_millis(1000));
    assert_eq!(h.probe.attempts("a"), 1);
    assert_eq!(status(&h.state(id).await, "a"), Some(StepStatus::Failed));
}

#[tokio::test(start_paused = true)]
async fn the_run_timeout_stops_the_run() {
    let h = Harness::new();
    let mut wf = single(step("a").with_params(json!({ "sleep_ms": 60_000 })));
    wf.settings.timeout_ms = 500;
    let began = Instant::now();
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Failed);
    let error = result.error.unwrap();
    assert_eq!(
        (error.node_id, error.error.code.as_str()),
        (None, "run_timeout")
    );
    assert_eq!(began.elapsed(), Duration::from_millis(500));
    assert_eq!(status(&h.state(id).await, "a"), Some(StepStatus::Cancelled));
}

#[tokio::test(start_paused = true)]
async fn cancelling_during_backoff_ends_the_run_without_waiting() {
    let h = Harness::new();
    let params = json!({ "fail": { "retryable": true } });
    let wf = single(flaky("a", params, 5, 60_000, Backoff::Fixed));
    let handle = h.start(&wf).await;
    let id = handle.run_id;
    let watcher = h.watch(id);
    // Let the first attempt fail and the step start waiting.
    while h.probe.attempts("a") < 1 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let began = Instant::now();
    h.engine.cancel(id).await.unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Cancelled);
    assert!(began.elapsed() < Duration::from_secs(1));
    assert_eq!(h.probe.attempts("a"), 1, "no attempt after the cancel");
    let state = h.state(id).await;
    assert_eq!(state.run.status, RunStatus::Cancelled);
    assert_eq!(status(&state, "a"), Some(StepStatus::Cancelled));
    let events = watcher.await.unwrap();
    assert!(matches!(
        events.last().unwrap().kind,
        RunEventKind::RunFinished {
            status: RunStatus::Cancelled,
            ..
        }
    ));
}

#[tokio::test(start_paused = true)]
async fn cancelling_stops_a_step_that_ignores_cancellation() {
    let h = Harness::new();
    let wf = single(step("a").with_params(json!({ "sleep_ms": 1_000_000 })));
    let handle = h.start(&wf).await;
    let id = handle.run_id;
    while h.probe.attempts("a") < 1 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    h.engine.cancel(id).await.unwrap();
    let result = handle.result.await.unwrap();
    assert_eq!(result.status, RunStatus::Cancelled);
    assert_eq!(status(&h.state(id).await, "a"), Some(StepStatus::Cancelled));
}

#[tokio::test(start_paused = true)]
async fn cancel_refuses_runs_that_ended_and_runs_that_do_not_exist() {
    let h = Harness::new();
    let wf = single(step("a"));
    let (id, result) = h.run(&wf).await;
    assert_eq!(result.status, RunStatus::Success);
    assert!(matches!(
        h.engine.cancel(id).await,
        Err(EngineError::Conflict(_))
    ));
    assert!(matches!(
        h.engine.cancel(ironpipe_core::RunId::new()).await,
        Err(EngineError::NotFound(_))
    ));
}
