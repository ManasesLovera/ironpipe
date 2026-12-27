//! One module per API area, all mounted here.

mod agent_chat;
mod agent_hooks;
mod agent_whatsapp_web;
mod agents;
mod assets;
mod auth;
mod chat;
mod config;
mod credentials;
mod events;
mod forms;
mod hooks;
mod node_types;
mod openai;
mod resume;
mod runs;
mod schedules;
mod setup;
mod tools;
pub(crate) mod workflows;

use axum::{Router, http::HeaderValue};

use crate::state::AppState;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .merge(agent_chat::router())
        .merge(agent_hooks::router())
        .merge(agent_whatsapp_web::router())
        .merge(agents::router())
        .merge(assets::router())
        .merge(auth::router())
        .merge(chat::router())
        .merge(config::router())
        .merge(credentials::router())
        .merge(events::router())
        .merge(forms::router())
        .merge(hooks::router())
        .merge(node_types::router())
        .merge(openai::router())
        .merge(resume::router())
        .merge(runs::router())
        .merge(schedules::router())
        .merge(setup::router())
        .merge(tools::router())
        .merge(workflows::router())
}

/// Parses a webhook request body exactly as the public webhook routes do, for
/// fuzz targets.
pub(crate) fn parse_webhook_body(content_type: Option<&str>, body: &[u8]) -> bool {
    let header = content_type.and_then(|value| HeaderValue::from_str(value).ok());
    hooks::parse_body(header.as_ref(), body).is_ok()
}
