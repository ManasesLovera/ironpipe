//! One module per API area, all mounted here.

mod assets;
mod auth;
mod chat;
mod config;
mod credentials;
mod events;
mod forms;
mod hooks;
mod node_types;
mod resume;
mod runs;
mod schedules;
mod setup;
mod tools;
pub(crate) mod workflows;

use axum::Router;

use crate::state::AppState;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .merge(assets::router())
        .merge(auth::router())
        .merge(chat::router())
        .merge(config::router())
        .merge(credentials::router())
        .merge(events::router())
        .merge(forms::router())
        .merge(hooks::router())
        .merge(node_types::router())
        .merge(resume::router())
        .merge(runs::router())
        .merge(schedules::router())
        .merge(setup::router())
        .merge(tools::router())
        .merge(workflows::router())
}
