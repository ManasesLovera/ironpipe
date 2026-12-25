//! Routes of the `setup` API area.

use std::collections::BTreeMap;

use axum::{Json, Router, extract::State, http::HeaderMap, routing::get};
use axum_extra::extract::cookie::CookieJar;
use ironpipe_core::{
    Issue,
    store::{Owner, StoreError},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use subtle::ConstantTimeEq as _;

use crate::{
    auth::{session_cookie, start_session, user_agent, validate_password},
    config::TIMEZONE_SETTING,
    error::{ApiError, ApiJson},
    middleware::ClientIp,
    secrets::hash_token,
    state::AppState,
};

use super::auth::Me;

#[derive(Debug, Serialize)]
struct SetupState {
    required: bool,
    code_required: bool,
}

#[derive(Debug, Default, Deserialize)]
struct SetupRequest {
    #[serde(default)]
    password: String,
    #[serde(default)]
    timezone: String,
    #[serde(default)]
    setup_code: Option<String>,
}

pub(crate) fn router() -> Router<AppState> {
    Router::new().route("/api/setup", get(setup_state).post(setup))
}

async fn setup_state(State(state): State<AppState>) -> Result<Json<SetupState>, ApiError> {
    let required = state.store().owner().await?.is_none();
    Ok(Json(SetupState {
        required,
        code_required: required && state.setup_code_required(),
    }))
}

async fn setup(
    State(state): State<AppState>,
    client: ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    ApiJson(request): ApiJson<SetupRequest>,
) -> Result<(CookieJar, Json<Me>), ApiError> {
    if state.store().owner().await?.is_some() {
        return Err(setup_done());
    }

    if let Some(expected) = state.setup_code() {
        let key = client.limiter_key();
        let now = state.clock().now();
        if let Some(wait) = state.limiter().retry_after("setup", &key, now) {
            return Err(ApiError::rate_limited(seconds_or_one(wait)));
        }
        if !code_matches(expected, request.setup_code.as_deref()) {
            state.limiter().record_failure("setup", &key, now);
            return Err(ApiError::forbidden(
                "setup_code_invalid",
                "The setup code is not correct. Check the terminal where ironpipe is running.",
            ));
        }
        state.limiter().clear("setup", &key);
    }

    let timezone = request.timezone.trim();
    let mut issues = Vec::new();
    if let Err(message) = validate_password(&request.password) {
        issues.push(issue("password", message));
    }
    if timezone.parse::<chrono_tz::Tz>().is_err() {
        issues.push(issue("timezone", "Choose a valid timezone."));
    }
    if !issues.is_empty() {
        return Err(ApiError::validation(
            "Fix the highlighted fields and try again.",
            issues,
        ));
    }

    let password_hash = crate::auth::hash_password(request.password).await?;
    let now = state.clock().now();
    let owner = Owner {
        password_hash,
        created_at: now,
    };
    match state.store().create_owner(owner).await {
        Ok(()) => {}
        Err(StoreError::AlreadyExists(_)) => return Err(setup_done()),
        Err(error) => return Err(error.into()),
    }

    state
        .store()
        .set_settings(BTreeMap::from([(
            TIMEZONE_SETTING.to_owned(),
            Value::String(timezone.to_owned()),
        )]))
        .await?;
    let token = start_session(&state, user_agent(&headers), client.recorded()).await?;
    let jar = jar.add(session_cookie(state.config(), token));
    Ok((
        jar,
        Json(Me {
            timezone: timezone.to_owned(),
        }),
    ))
}

fn setup_done() -> ApiError {
    ApiError::conflict("setup_done", "ironpipe is already set up. Sign in instead.")
}

fn issue(path: &str, message: impl Into<String>) -> Issue {
    Issue {
        path: path.to_owned(),
        node_id: None,
        message: message.into(),
    }
}

fn code_matches(expected: &str, provided: Option<&str>) -> bool {
    let Some(provided) = provided else {
        return false;
    };
    let provided = hash_token(provided.trim());
    let expected = hash_token(expected);
    provided.as_slice().ct_eq(expected.as_slice()).into()
}

fn seconds_or_one(wait: std::time::Duration) -> u64 {
    wait.as_secs().max(1)
}
