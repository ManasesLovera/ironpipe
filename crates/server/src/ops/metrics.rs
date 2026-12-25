//! The optional Prometheus metrics route.
//!
//! `GET /metrics` is off by default. Enable it with the `metrics_enabled` boolean
//! setting or `IRONPIPE_METRICS_ENABLED=true`; set the environment variable to
//! `false` to turn it off again. Disabled, the route answers `404`.
//!
//! The response contains only build, uptime, database size, retained-run counts,
//! retention configuration, and retention deletion counts. It never includes
//! workflow names, identifiers, run data, variable values, or secrets.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use axum::{
    Router,
    extract::State,
    http::{StatusCode, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
    routing::get,
};
use ironpipe_core::store::{RunFilter, SettingKey, SettingsStoreExt};

use crate::config::MAX_RUN_RETENTION_DAYS;
use crate::state::AppState;

/// Setting key that enables metrics when set to `true`.
pub const METRICS_SETTING: &str = "metrics_enabled";
/// Environment variable that overrides the metrics setting.
pub const METRICS_ENABLED_ENV: &str = "IRONPIPE_METRICS_ENABLED";
/// Content type of the Prometheus text exposition format.
const METRICS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";
/// Runs read per page while counting stored runs by status.
const COUNT_PAGE: u32 = 500;

static STARTED: OnceLock<Instant> = OnceLock::new();
static RETENTION_DELETED: AtomicU64 = AtomicU64::new(0);

/// Records how many expired runs retention deleted.
pub(crate) fn add_retention_deleted(count: u64) {
    if count > 0 {
        RETENTION_DELETED.fetch_add(count, Ordering::Relaxed);
    }
}

pub(crate) fn router() -> Router<AppState> {
    STARTED.get_or_init(Instant::now);
    Router::new().route("/metrics", get(metrics))
}

async fn metrics(State(state): State<AppState>) -> Response {
    if !enabled(&state).await {
        return (
            StatusCode::NOT_FOUND,
            [(CONTENT_TYPE, "text/plain; charset=utf-8")],
            "not found\n",
        )
            .into_response();
    }
    let body = render(&state).await;
    (StatusCode::OK, [(CONTENT_TYPE, METRICS_CONTENT_TYPE)], body).into_response()
}

async fn enabled(state: &AppState) -> bool {
    if let Ok(value) = std::env::var(METRICS_ENABLED_ENV) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return matches!(
                trimmed.to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
    }
    match state.store().get_setting(METRICS_SETTING).await {
        Ok(Some(serde_json::Value::Bool(value))) => value,
        Ok(Some(serde_json::Value::String(value))) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Ok(Some(serde_json::Value::Number(number))) => number.as_i64() == Some(1),
        Ok(_) => false,
        Err(error) => {
            tracing::warn!(%error, "could not read the metrics setting");
            false
        }
    }
}

async fn render(state: &AppState) -> String {
    let config = state.config();
    let started = STARTED.get_or_init(Instant::now);
    let uptime = started.elapsed().as_secs_f64();
    let database_bytes = std::fs::metadata(config.db_path())
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    let retention_days = match state
        .store()
        .get_typed(&SettingKey::<u32>::new("run_retention_days"))
        .await
    {
        Ok(Some(days)) if (1..=MAX_RUN_RETENTION_DAYS).contains(&days) => days,
        _ => config.run_retention_days,
    };

    let mut out = String::new();
    out.push_str("# HELP ironpipe_info Build information.\n");
    out.push_str("# TYPE ironpipe_info gauge\n");
    out.push_str(&format!(
        "ironpipe_info{{version=\"{}\"}} 1\n",
        escape_label(env!("CARGO_PKG_VERSION"))
    ));
    out.push_str("# HELP ironpipe_uptime_seconds Seconds since the server process started.\n");
    out.push_str("# TYPE ironpipe_uptime_seconds gauge\n");
    out.push_str(&format!("ironpipe_uptime_seconds {uptime:.3}\n"));
    out.push_str("# HELP ironpipe_database_bytes Size of the SQLite database file.\n");
    out.push_str("# TYPE ironpipe_database_bytes gauge\n");
    out.push_str(&format!("ironpipe_database_bytes {database_bytes}\n"));
    out.push_str("# HELP ironpipe_run_retention_days Days finished runs are kept.\n");
    out.push_str("# TYPE ironpipe_run_retention_days gauge\n");
    out.push_str(&format!("ironpipe_run_retention_days {retention_days}\n"));
    out.push_str("# HELP ironpipe_max_concurrent_runs Configured run concurrency limit.\n");
    out.push_str("# TYPE ironpipe_max_concurrent_runs gauge\n");
    out.push_str(&format!(
        "ironpipe_max_concurrent_runs {}\n",
        config.max_concurrent_runs
    ));
    out.push_str("# HELP ironpipe_retention_deleted_total Finished runs deleted by retention.\n");
    out.push_str("# TYPE ironpipe_retention_deleted_total counter\n");
    out.push_str(&format!(
        "ironpipe_retention_deleted_total {}\n",
        RETENTION_DELETED.load(Ordering::Relaxed)
    ));

    match run_counts(state).await {
        Ok(counts) => {
            out.push_str("# HELP ironpipe_runs Stored runs by status.\n");
            out.push_str("# TYPE ironpipe_runs gauge\n");
            for status in STATUSES {
                let count = counts
                    .iter()
                    .find(|(name, _)| *name == status)
                    .map(|(_, count)| *count)
                    .unwrap_or(0);
                out.push_str(&format!("ironpipe_runs{{status=\"{status}\"}} {count}\n"));
            }
        }
        Err(error) => {
            tracing::warn!(%error, "could not count stored runs for metrics");
        }
    }
    out
}

const STATUSES: [&str; 6] = [
    "queued",
    "running",
    "waiting",
    "success",
    "failed",
    "cancelled",
];

async fn run_counts(
    state: &AppState,
) -> Result<Vec<(&'static str, u64)>, ironpipe_core::store::StoreError> {
    let mut counts: Vec<(&'static str, u64)> =
        STATUSES.into_iter().map(|status| (status, 0)).collect();
    let mut after = None;
    loop {
        let page = state
            .store()
            .list_runs(&RunFilter {
                limit: COUNT_PAGE,
                after,
                ..RunFilter::default()
            })
            .await?;
        for run in &page.runs {
            if let Some((_, count)) = counts
                .iter_mut()
                .find(|(name, _)| *name == run.status.as_str())
            {
                *count = count.saturating_add(1);
            }
        }
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    Ok(counts)
}

fn escape_label(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}
