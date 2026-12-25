//! The `retention` background service.
//!
//! Runs a retention pass when the server starts, then once per
//! [`crate::ops::retention::PRUNE_INTERVAL`]. Each pass deletes expired finished
//! runs in small batches with a pause between them, so active and waiting runs
//! keep running normally. A failed pass is retried sooner, without stopping the
//! service.
//!
//! If the clock jumps forwards by more than two intervals or backwards between
//! passes, the service skips that pass and retries at the next interval. A large
//! clock correction therefore cannot delete a whole group of runs at once.

use std::time::Duration;

use chrono::TimeDelta;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::ops::retention::{PRUNE_INTERVAL, prune_expired};
use crate::state::AppState;

/// Delay before retrying after a storage failure.
const RETRY_DELAY: Duration = Duration::from_secs(60);

/// Spawns the service's tasks. They must end when `shutdown` is cancelled.
pub(crate) fn start(state: &AppState, tasks: &mut JoinSet<()>, shutdown: &CancellationToken) {
    let state = state.clone();
    let shutdown = shutdown.clone();
    tasks.spawn(async move {
        run(&state, &shutdown).await;
    });
}

fn interval_delta() -> TimeDelta {
    TimeDelta::from_std(PRUNE_INTERVAL).unwrap_or_else(|_| TimeDelta::minutes(60))
}

async fn run(state: &AppState, shutdown: &CancellationToken) {
    let mut last_now = None;
    let max_jump = interval_delta() * 2;
    loop {
        if shutdown.is_cancelled() {
            return;
        }
        let now = state.clock().now();
        let jumped = last_now.is_some_and(|previous| {
            now < previous || now.signed_duration_since(previous) > max_jump
        });
        last_now = Some(now);
        let wait = if jumped {
            tracing::warn!("the system clock jumped; skipping this retention pass");
            PRUNE_INTERVAL
        } else {
            match prune_expired(state, now, shutdown).await {
                Ok(_) => PRUNE_INTERVAL,
                Err(error) => {
                    tracing::warn!(%error, "could not prune expired runs; retrying soon");
                    RETRY_DELAY
                }
            }
        };
        let wake =
            state.clock().now() + TimeDelta::from_std(wait).unwrap_or_else(|_| interval_delta());
        tokio::select! {
            () = shutdown.cancelled() => return,
            () = state.clock().sleep_until(wake) => {}
        }
    }
}
