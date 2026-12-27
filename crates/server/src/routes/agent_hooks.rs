//! The public Meta webhooks of WhatsApp Cloud and Instagram channels.

use std::time::Duration;

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, RawQuery, State, rejection::BytesRejection},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use ironpipe_core::{AgentChannel, AgentChannelId, AgentId, Credential, CredentialError};
use serde_json::Value;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq as _;
use tower_http::timeout::TimeoutLayer;

use crate::{agents::meta, error::ApiError, pages::limit, state::AppState};

const MAX_BODY_BYTES: usize = 1024 * 1024;
const REQUESTS_PER_MINUTE: usize = 120;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/agent-hook/{channel_id}", get(verify).post(receive))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ))
}

fn rejected() -> ApiError {
    ApiError::forbidden("verification_failed", "The request could not be verified.")
}

/// The channel of the address and its credential.
async fn open(state: &AppState, id: &str) -> Result<(AgentId, AgentChannel, Credential), ApiError> {
    let missing = || ApiError::not_found("channel");
    let id: AgentChannelId = id.parse().map_err(|_| missing())?;
    let (agent_id, channel) = meta::find_channel(state, id).await?.ok_or_else(missing)?;
    let credential = meta::credential(state, &channel)
        .await
        .map_err(|error| match error {
            CredentialError::Unavailable(_) => ApiError::internal(error),
            CredentialError::NotFound(_) | CredentialError::Decrypt => rejected(),
        })?;
    Ok((agent_id, channel, credential))
}

/// A secret of the credential; a blank one verifies nothing.
fn secret<'a>(credential: &'a Credential, key: &str) -> Result<&'a str, ApiError> {
    credential
        .field(key)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(rejected)
}

/// Meta's subscription check.
async fn verify(
    State(state): State<AppState>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<String, ApiError> {
    let (_, _, credential) = open(&state, &id).await?;
    let expected = secret(&credential, "verify_token")?.trim();
    let (mut mode, mut token, mut challenge) = (None, None, None);
    for (key, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match &*key {
            "hub.mode" => mode = Some(value.into_owned()),
            "hub.verify_token" => token = Some(value.into_owned()),
            "hub.challenge" => challenge = Some(value.into_owned()),
            _ => {}
        }
    }
    // Digests, so that the comparison takes the same time for every length.
    let matches = token.is_some_and(|token| {
        bool::from(Sha256::digest(token.trim()).ct_eq(&Sha256::digest(expected)))
    });
    if mode.as_deref() != Some("subscribe") || !matches {
        return Err(rejected());
    }
    challenge.ok_or_else(rejected)
}

/// A webhook delivery. Turns run after the response.
async fn receive(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<StatusCode, ApiError> {
    let (agent_id, channel, credential) = open(&state, &id).await?;
    let body = body.map_err(|rejection| {
        if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ApiError::body_too_large()
        } else {
            ApiError::malformed("The request body could not be read.")
        }
    })?;
    let app_secret = secret(&credential, "app_secret")?;
    let signed = headers
        .get("x-hub-signature-256")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|header| meta::signature_matches(app_secret, &body, header));
    if !signed {
        return Err(rejected());
    }
    let now = state.clock().now();
    limit::check(
        &format!("agent-hook:{}", channel.id),
        REQUESTS_PER_MINUTE,
        60,
        now,
    )
    .map_err(ApiError::rate_limited)?;

    // Meta would repeat a body that is not JSON for days, so it is accepted and dropped.
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        tracing::warn!(channel = %channel.id, "ignored a webhook body that is not JSON");
        return Ok(StatusCode::OK);
    };
    for message in meta::parse(channel.kind, &credential, &payload) {
        if state
            .store()
            .record_channel_event(channel.id, &message.id, now)
            .await?
        {
            meta::schedule(&state, agent_id, channel.id, message);
        }
    }
    Ok(StatusCode::OK)
}
