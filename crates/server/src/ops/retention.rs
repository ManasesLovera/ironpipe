//! Deleting expired finished runs in small batches.
//!
//! The retention period comes from the `run_retention_days` setting, falling back to
//! the server configuration. Only runs that ended before the cutoff are deleted:
//! queued, running, and waiting runs have no end time, so retention never touches
//! them. Each batch is small and pauses briefly between batches so active runs keep
//! progressing.

use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use ironpipe_core::{
    CancellationToken,
    store::{SettingKey, SettingsStoreExt, StoreError},
};

use super::metrics;
use crate::config::MAX_RUN_RETENTION_DAYS;
use crate::state::AppState;

/// Maximum runs deleted in one batch.
pub const BATCH_SIZE: u32 = 200;
/// How long the background service waits between retention passes.
pub const PRUNE_INTERVAL: Duration = Duration::from_secs(3600);
/// Pause between batches so concurrent active runs get the writer and the runtime.
pub const BATCH_PAUSE: Duration = Duration::from_millis(1);

/// What one retention pass did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PruneReport {
    /// Finished runs deleted.
    pub deleted: u64,
    /// Delete batches that removed at least one run.
    pub batches: u32,
    /// Retention period used, in days.
    pub retention_days: u32,
}

/// Deletes finished runs older than the retention setting as of `now`.
///
/// Every batch deletes at most [`BATCH_SIZE`] runs that ended before the cutoff,
/// then yields and pauses before the next batch. The pass stops early when
/// `cancel` is cancelled. Active and waiting runs are never deleted.
///
/// # Errors
///
/// Returns a storage error if reading the setting or deleting a batch fails.
pub async fn prune_expired(
    state: &AppState,
    now: DateTime<Utc>,
    cancel: &CancellationToken,
) -> Result<PruneReport, StoreError> {
    let retention_days = retention_days(state).await?;
    let cutoff = now - TimeDelta::days(i64::from(retention_days));
    let mut deleted: u64 = 0;
    let mut batches: u32 = 0;

    loop {
        if cancel.is_cancelled() {
            break;
        }
        let batch = state
            .store()
            .delete_runs_ended_before(cutoff, BATCH_SIZE)
            .await?;
        if batch == 0 {
            break;
        }
        deleted = deleted.saturating_add(batch);
        batches = batches.saturating_add(1);
        metrics::add_retention_deleted(batch);
        if batch < u64::from(BATCH_SIZE) {
            break;
        }
        tokio::task::yield_now().await;
        tokio::select! {
            () = cancel.cancelled() => break,
            () = tokio::time::sleep(BATCH_PAUSE) => {}
        }
    }

    if deleted > 0 {
        tracing::info!(deleted, batches, retention_days, "deleted expired runs");
    } else {
        tracing::debug!(retention_days, "no expired runs to delete");
    }
    Ok(PruneReport {
        deleted,
        batches,
        retention_days,
    })
}

async fn retention_days(state: &AppState) -> Result<u32, StoreError> {
    let setting = SettingKey::<u32>::new("run_retention_days");
    let configured = state.config().run_retention_days;
    match state.store().get_typed(&setting).await? {
        Some(days) if (1..=MAX_RUN_RETENTION_DAYS).contains(&days) => Ok(days),
        Some(days) => {
            tracing::warn!(
                days,
                fallback = configured,
                "the stored run_retention_days value is out of range; using the configuration value"
            );
            Ok(configured)
        }
        None => Ok(configured),
    }
}
