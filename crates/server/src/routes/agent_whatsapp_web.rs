//! Pairing, status, and logout of a WhatsApp Web channel.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use ironpipe_core::{AgentChannel, AgentChannelId, AgentChannelKind, AgentId};

use crate::{
    agents::{WhatsAppWebAction as Action, WhatsAppWebStatus as Status},
    error::ApiError,
    state::AppState,
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/agents/{id}/channels/{channel_id}/pair", post(pair))
        .route("/api/agents/{id}/channels/{channel_id}/status", get(status))
        .route(
            "/api/agents/{id}/channels/{channel_id}/logout",
            post(logout),
        )
}

type Ids = Path<(String, String)>;

async fn find(
    state: &AppState,
    (id, channel_id): (String, String),
) -> Result<(AgentId, AgentChannel), ApiError> {
    let id: AgentId = id.parse().map_err(|_| ApiError::not_found("agent"))?;
    let channel_id: AgentChannelId = channel_id
        .parse()
        .map_err(|_| ApiError::not_found("channel"))?;
    let agent = state
        .store()
        .get_agent(id)
        .await?
        .ok_or_else(|| ApiError::not_found("agent"))?;
    let channel = agent
        .channels
        .into_iter()
        .find(|channel| channel.id == channel_id)
        .ok_or_else(|| ApiError::not_found("channel"))?;
    if channel.kind != AgentChannelKind::WhatsappWeb {
        return Err(ApiError::conflict(
            "wrong_channel_kind",
            "This is not a WhatsApp Web channel.",
        ));
    }
    Ok((id, channel))
}

async fn run(
    state: &AppState,
    agent_id: AgentId,
    channel_id: AgentChannelId,
    action: Action,
) -> Result<Json<Status>, ApiError> {
    state
        .whatsapp_web()
        .request(agent_id, channel_id, action)
        .await
        .map(Json)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                "WhatsApp Web is not available right now. Try again.",
            )
        })
}

async fn pair(State(state): State<AppState>, Path(ids): Ids) -> Result<Json<Status>, ApiError> {
    let (agent_id, channel) = find(&state, ids).await?;
    if !channel.enabled {
        return Err(ApiError::conflict(
            "channel_disabled",
            "Turn the channel on before pairing it.",
        ));
    }
    run(&state, agent_id, channel.id, Action::Pair).await
}

async fn status(State(state): State<AppState>, Path(ids): Ids) -> Result<Json<Status>, ApiError> {
    let (_, channel) = find(&state, ids).await?;
    // A channel just turned off may not have stopped yet.
    Ok(Json(if channel.enabled {
        state.whatsapp_web().status(channel.id)
    } else {
        Status::default()
    }))
}

async fn logout(State(state): State<AppState>, Path(ids): Ids) -> Result<Json<Status>, ApiError> {
    let (agent_id, channel) = find(&state, ids).await?;
    run(&state, agent_id, channel.id, Action::Logout).await
}
