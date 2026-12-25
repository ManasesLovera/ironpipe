//! Routes of the `schedules` API area: next run times for a cron expression.

use axum::{Json, Router, extract::State, routing::post};
use chrono::{DateTime, Utc};
use ironpipe_core::Issue;
use ironpipe_triggers::schedule::{ScheduleError, preview_cron};
use serde::{Deserialize, Serialize};

use crate::{
    error::{ApiError, ApiJson},
    state::AppState,
};

/// Fire times returned when the request does not choose a count.
const DEFAULT_PREVIEW_COUNT: usize = 5;
/// Largest count accepted by the preview route.
const MAX_PREVIEW_COUNT: usize = 50;

pub(crate) fn router() -> Router<AppState> {
    Router::new().route("/api/schedules/preview", post(preview_schedule))
}

#[derive(Debug, Default, Deserialize)]
struct SchedulePreviewRequest {
    #[serde(default)]
    cron: String,
    #[serde(default)]
    timezone: Option<String>,
    #[serde(default)]
    count: Option<usize>,
}

#[derive(Debug, Serialize)]
struct SchedulePreview {
    next: Vec<DateTime<Utc>>,
}

async fn preview_schedule(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<SchedulePreviewRequest>,
) -> Result<Json<SchedulePreview>, ApiError> {
    let count = request.count.unwrap_or(DEFAULT_PREVIEW_COUNT);
    if count == 0 || count > MAX_PREVIEW_COUNT {
        return Err(field_error(
            "count",
            format!("Enter a number from 1 to {MAX_PREVIEW_COUNT}."),
        ));
    }
    let timezone = match request.timezone.as_deref().map(str::trim) {
        Some(timezone) if !timezone.is_empty() => timezone.to_owned(),
        _ => state.timezone().await?,
    };
    let next = preview_cron(&request.cron, &timezone, state.clock().now(), count)
        .map_err(schedule_error)?;
    Ok(Json(SchedulePreview { next }))
}

fn schedule_error(error: ScheduleError) -> ApiError {
    let path = match &error {
        ScheduleError::InvalidTimezone => "timezone",
        ScheduleError::InvalidInterval => "interval",
        ScheduleError::InvalidMode(_) => "mode",
        ScheduleError::InvalidMissedRunPolicy(_) => "missed_run_policy",
        ScheduleError::InvalidCron | ScheduleError::NoOccurrence => "cron",
    };
    field_error(path, error.to_string())
}

fn field_error(path: &str, message: impl Into<String>) -> ApiError {
    let message = message.into();
    ApiError::validation(
        message.clone(),
        vec![Issue {
            path: path.to_owned(),
            node_id: None,
            message,
        }],
    )
}
