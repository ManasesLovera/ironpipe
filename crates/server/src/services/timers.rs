//! The `timers` background service.
//!
//! Wakes waits and timeouts that are due, including those that became due while the
//! application was stopped. The service keeps no task per wait: it asks the store
//! for the earliest `wake_at` (an indexed minimum), sleeps on the injected clock
//! until then, and reads only due suspensions in batches. Because a new wait has no
//! notification of its own, the wait also rechecks the earliest time periodically,
//! so a wait or timeout added while the service sleeps until a later time is picked
//! up without a restart.
//!
//! A due suspension is claimed by [`ironpipe_core::RunLauncher::resume`]. A
//! [`ironpipe_core::SuspendKind::Timer`] wait resumes with
//! [`ironpipe_core::ResumeData::Timer`] and the other kinds resume with
//! [`ironpipe_core::ResumeData::TimedOut`]. A claim that lost a race to a person or
//! a cancellation is ignored.
//!
//! Recorded measurement on Linux in a debug test build with the in-memory store:
//! waking one due timer took about 3.6 ms with no other waits and about 7.8 ms with
//! 10,000 future waiting timers. The SQLite store reads only the indexed earliest
//! wake time and the due rows; `ten_thousand_waiting_timers_do_not_delay_a_due_one`
//! prints both values on every run.

use std::time::Duration;

use ironpipe_core::{EngineError, ResumeData, RunLauncher, SuspendKind, store::StoreError};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::state::AppState;

/// Most due suspensions read and resumed in one batch.
const DUE_BATCH: u32 = 200;
/// How often the earliest wake time is rechecked, to notice a new earlier wait.
const RECHECK_INTERVAL: Duration = Duration::from_millis(200);
/// Delay before retrying after a storage failure.
const RETRY_INTERVAL: Duration = Duration::from_millis(500);

/// Spawns the service's tasks. They must end when `shutdown` is cancelled.
pub(crate) fn start(state: &AppState, tasks: &mut JoinSet<()>, shutdown: &CancellationToken) {
    // Resume links must use the configured public address.
    state
        .engine()
        .set_public_url(state.config().public_url.as_str());
    let state = state.clone();
    let shutdown = shutdown.clone();
    tasks.spawn(async move {
        run(&state, &shutdown).await;
    });
}

fn resume_data(kind: SuspendKind) -> Option<ResumeData> {
    match kind {
        SuspendKind::Timer => Some(ResumeData::Timer),
        SuspendKind::Webhook | SuspendKind::Form | SuspendKind::Approval => {
            Some(ResumeData::TimedOut)
        }
        SuspendKind::ChildRun => None,
    }
}

enum DrainOutcome {
    Done,
    ShuttingDown,
}

async fn run(state: &AppState, shutdown: &CancellationToken) {
    loop {
        if shutdown.is_cancelled() {
            return;
        }
        match drain_due(state, shutdown).await {
            Ok(DrainOutcome::Done) => {}
            Ok(DrainOutcome::ShuttingDown) => return,
            Err(error) => {
                tracing::warn!(%error, "could not wake due waits; retrying");
                if wait_or_shutdown(shutdown, RETRY_INTERVAL).await {
                    return;
                }
                continue;
            }
        }
        let next = match state.store().next_wake_at().await {
            Ok(next) => next,
            Err(error) => {
                tracing::warn!(%error, "could not read the next wake time; retrying");
                if wait_or_shutdown(shutdown, RETRY_INTERVAL).await {
                    return;
                }
                continue;
            }
        };
        let now = state.clock().now();
        match next {
            Some(wake) if wake > now => {
                tokio::select! {
                    () = shutdown.cancelled() => return,
                    () = state.clock().sleep_until(wake) => {}
                    () = tokio::time::sleep(RECHECK_INTERVAL) => {}
                }
            }
            Some(_) => {
                // The wake time passed between the two reads; drain it now.
                continue;
            }
            None => {
                if wait_or_shutdown(shutdown, RECHECK_INTERVAL).await {
                    return;
                }
            }
        }
    }
}

async fn wait_or_shutdown(shutdown: &CancellationToken, wait: Duration) -> bool {
    tokio::select! {
        () = shutdown.cancelled() => true,
        () = tokio::time::sleep(wait) => false,
    }
}

async fn drain_due(
    state: &AppState,
    shutdown: &CancellationToken,
) -> Result<DrainOutcome, StoreError> {
    loop {
        let now = state.clock().now();
        let due = state.store().list_due(now, DUE_BATCH).await?;
        if due.is_empty() {
            return Ok(DrainOutcome::Done);
        }
        let count = u32::try_from(due.len()).unwrap_or(DUE_BATCH);
        let mut handled: u32 = 0;
        for suspension in due {
            if shutdown.is_cancelled() {
                return Ok(DrainOutcome::ShuttingDown);
            }
            let Some(data) = resume_data(suspension.kind) else {
                continue;
            };
            handled = handled.saturating_add(1);
            match state.engine().resume(suspension.id, data).await {
                Ok(()) => {}
                Err(EngineError::Conflict(_)) => {
                    // A person, a cancellation, or another timer won the claim.
                }
                Err(EngineError::NotFound(_)) => {}
                Err(EngineError::ShuttingDown) => return Ok(DrainOutcome::ShuttingDown),
                Err(EngineError::Store(error)) => return Err(error),
                Err(other) => {
                    tracing::warn!(
                        suspension = %suspension.id,
                        run = %suspension.run_id,
                        error = %other,
                        "could not wake a due wait"
                    );
                }
            }
        }
        if count < DUE_BATCH || handled == 0 {
            return Ok(DrainOutcome::Done);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_waits_wake_with_timer_and_the_rest_with_timed_out() {
        assert_eq!(resume_data(SuspendKind::Timer), Some(ResumeData::Timer));
        for kind in [
            SuspendKind::Webhook,
            SuspendKind::Form,
            SuspendKind::Approval,
        ] {
            assert_eq!(resume_data(kind), Some(ResumeData::TimedOut));
        }
        assert_eq!(resume_data(SuspendKind::ChildRun), None);
    }
}
