//! Routes of the `config` API area: workspace variables and typed settings.

use std::collections::BTreeMap;

use axum::{Json, Router, extract::State, routing::get};
use ironpipe_core::{
    Issue,
    store::{SettingKey, SettingsStoreExt},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::{
    config::{ConfigError, MAX_CONCURRENT_RUNS_LIMIT, MAX_RUN_RETENTION_DAYS, TIMEZONE_SETTING},
    error::{ApiError, ApiJson},
    state::AppState,
};

/// Setting key that stores how long finished runs are kept.
const RETENTION_SETTING: SettingKey<u32> = SettingKey::new("run_retention_days");
/// Setting key that stores the public URL.
const PUBLIC_URL_SETTING: SettingKey<String> = SettingKey::new("public_url");
/// Setting key that stores the run concurrency limit.
const CONCURRENCY_SETTING: SettingKey<usize> = SettingKey::new("max_concurrent_runs");

/// Longest variable name accepted.
const MAX_VARIABLE_NAME_CHARS: usize = 128;

/// Other settings, shown alongside the timezone.
#[derive(Debug, Serialize)]
struct SettingsView {
    timezone: String,
    run_retention_days: u32,
    public_url: String,
    max_concurrent_runs: usize,
    data_dir: String,
    database_bytes: Option<u64>,
}

/// The settings after a save, plus which changes wait for a restart.
#[derive(Debug, Serialize)]
struct SettingsUpdateView {
    #[serde(flatten)]
    settings: SettingsView,
    restart_required: Vec<&'static str>,
}

/// A complete settings replacement.
#[derive(Debug, Deserialize)]
struct SettingsBody {
    timezone: String,
    run_retention_days: u32,
    public_url: String,
    max_concurrent_runs: usize,
}

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/variables", get(get_variables).put(put_variables))
        .route("/api/settings", get(get_settings).put(put_settings))
}

async fn get_variables(
    State(state): State<AppState>,
) -> Result<Json<BTreeMap<String, String>>, ApiError> {
    let stored = state.store().list_variables().await?;
    let variables = stored
        .into_iter()
        .map(|(key, value)| {
            let text = match value {
                Value::String(text) => text,
                other => other.to_string(),
            };
            (key, text)
        })
        .collect();
    Ok(Json(variables))
}

async fn put_variables(
    State(state): State<AppState>,
    ApiJson(variables): ApiJson<BTreeMap<String, String>>,
) -> Result<Json<BTreeMap<String, String>>, ApiError> {
    let mut issues = Vec::new();
    for key in variables.keys() {
        if let Some(message) = variable_key_issue(key) {
            let path = if key.is_empty() || key.trim().is_empty() {
                "key"
            } else {
                key.as_str()
            };
            issues.push(issue(path, message));
        }
    }
    if !issues.is_empty() {
        return Err(ApiError::validation(
            "Fix the highlighted fields and try again.",
            issues,
        ));
    }
    let replaced = variables
        .iter()
        .map(|(key, value)| (key.clone(), Value::String(value.clone())))
        .collect();
    state.store().replace_variables(replaced).await?;
    Ok(Json(variables))
}

/// Why a variable name is not acceptable, or `None` when it is.
fn variable_key_issue(key: &str) -> Option<&'static str> {
    if key.is_empty() {
        return Some("Enter a variable name.");
    }
    if key.chars().count() > MAX_VARIABLE_NAME_CHARS {
        return Some("Use at most 128 characters for a variable name.");
    }
    if key.trim() != key || key.chars().any(char::is_whitespace) {
        return Some("Remove spaces from the variable name.");
    }
    if key.chars().any(char::is_control) {
        return Some("Use printable characters for the variable name.");
    }
    None
}

async fn get_settings(State(state): State<AppState>) -> Result<Json<SettingsView>, ApiError> {
    let settings = current_settings(&state).await?;
    Ok(Json(settings))
}

async fn put_settings(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<SettingsBody>,
) -> Result<Json<SettingsUpdateView>, ApiError> {
    let config = state.config();
    let mut issues = Vec::new();

    let timezone = body.timezone.trim().to_owned();
    if timezone.parse::<chrono_tz::Tz>().is_err() {
        issues.push(issue("timezone", "Choose a valid timezone."));
    }

    if !(1..=MAX_RUN_RETENTION_DAYS).contains(&body.run_retention_days) {
        issues.push(issue(
            "run_retention_days",
            format!("Enter a number of days from 1 to {MAX_RUN_RETENTION_DAYS}."),
        ));
    }

    let public_url = validate_public_url(config, &body.public_url);
    if let Err(message) = &public_url {
        issues.push(issue("public_url", message.clone()));
    }

    if !(1..=MAX_CONCURRENT_RUNS_LIMIT).contains(&body.max_concurrent_runs) {
        issues.push(issue(
            "max_concurrent_runs",
            format!("Enter a number from 1 to {MAX_CONCURRENT_RUNS_LIMIT}."),
        ));
    }

    if !issues.is_empty() {
        return Err(ApiError::validation(
            "Fix the highlighted fields and try again.",
            issues,
        ));
    }

    // Every value is valid now; parse the public URL again so no `unwrap` is needed.
    let public_url = validate_public_url(config, &body.public_url)
        .map_err(|message| ApiError::field("public_url", message))?;

    let current = current_settings(&state).await?;
    let mut restart_required = Vec::new();
    if public_url != current.public_url {
        restart_required.push("public_url");
    }
    if body.max_concurrent_runs != current.max_concurrent_runs {
        restart_required.push("max_concurrent_runs");
    }

    let values = BTreeMap::from([
        (TIMEZONE_SETTING.to_owned(), Value::String(timezone.clone())),
        (
            RETENTION_SETTING.name.to_owned(),
            json!(body.run_retention_days),
        ),
        (
            PUBLIC_URL_SETTING.name.to_owned(),
            Value::String(public_url.clone()),
        ),
        (
            CONCURRENCY_SETTING.name.to_owned(),
            json!(body.max_concurrent_runs),
        ),
    ]);
    state.store().set_settings(values).await?;

    Ok(Json(SettingsUpdateView {
        settings: current_settings(&state).await?,
        restart_required,
    }))
}

async fn current_settings(state: &AppState) -> Result<SettingsView, ApiError> {
    let config = state.config();
    let timezone = state.timezone().await?;
    let run_retention_days = state
        .store()
        .get_typed(&RETENTION_SETTING)
        .await?
        .unwrap_or(config.run_retention_days);
    let public_url = state
        .store()
        .get_typed(&PUBLIC_URL_SETTING)
        .await?
        .unwrap_or_else(|| public_url_text(&config.public_url));
    let max_concurrent_runs = state
        .store()
        .get_typed(&CONCURRENCY_SETTING)
        .await?
        .unwrap_or(config.max_concurrent_runs);
    Ok(SettingsView {
        timezone,
        run_retention_days,
        public_url,
        max_concurrent_runs,
        data_dir: config.data_dir.display().to_string(),
        database_bytes: std::fs::metadata(config.db_path()).ok().map(|m| m.len()),
    })
}

fn public_url_text(url: &Url) -> String {
    url.as_str().trim_end_matches('/').to_owned()
}

/// Checks a public URL with the same rules as the server configuration and returns it
/// without a trailing slash.
fn validate_public_url(config: &crate::config::Config, raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let url = Url::parse(trimmed).map_err(|_| {
        "Enter a full URL starting with http:// or https://, such as http://localhost:7878."
            .to_owned()
    })?;
    let mut probe = config.clone();
    probe.public_url = url;
    match probe.validate() {
        Ok(()) => Ok(public_url_text(&probe.public_url)),
        Err(ConfigError::Invalid { message, .. }) => Err(format!("The public URL {message}.")),
        Err(other) => Err(format!("The public URL is not valid: {other}")),
    }
}

fn issue(path: &str, message: impl Into<String>) -> Issue {
    Issue {
        path: path.to_owned(),
        node_id: None,
        message: message.into(),
    }
}
