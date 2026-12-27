//! HTTP API, auth, services, public pages, and the embedded editor.

mod agents;
mod auth;
mod config;
mod credential_types;
mod error;
mod middleware;
pub mod ops;
mod pages;
mod routes;
mod secrets;
mod services;
mod state;

use std::net::SocketAddr;

use axum::{
    Json, Router, extract::DefaultBodyLimit, http::HeaderName, middleware as axum_middleware,
    routing::get,
};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinSet};
use tokio_util::sync::CancellationToken;
use tower_http::{
    compression::CompressionLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
};

pub use agents::{
    AgentChange, AgentChangeKind, WhatsAppWebConnection, WhatsAppWebError, WhatsAppWebEvent,
    WhatsAppWebFault, WhatsAppWebMessage, WhatsAppWebMode, WhatsAppWebTransport,
};
pub use auth::{ResetPasswordError, reset_password};
pub use config::{Config, ConfigError, ConfigOverrides};
pub use secrets::{SecretService, SecretsError};
pub use state::{AppState, OpenOptions, StartupError};

/// Parses a webhook request body exactly as the public webhook routes do.
///
/// Exposed for fuzz testing; returns whether the body parsed.
#[doc(hidden)]
#[must_use]
pub fn parse_webhook_body_for_fuzz(content_type: Option<&str>, body: &[u8]) -> bool {
    routes::parse_webhook_body(content_type, body)
}

/// Builds the HTTP application around `state`.
///
/// Every `/api` route requires a session cookie or an API token, except setup and
/// login. Cookie-authenticated requests that change data must carry a matching
/// `Origin`. Responses carry request IDs, security headers, compression, and the
/// shared error format.
pub fn app(state: AppState) -> Router {
    let max_body_bytes = state.config().max_body_bytes;
    let request_id = HeaderName::from_static(middleware::REQUEST_ID_HEADER);
    Router::new()
        .route("/healthz", get(healthz))
        .merge(routes::router())
        .merge(ops::router())
        .fallback(middleware::not_found)
        .method_not_allowed_fallback(middleware::method_not_allowed)
        .layer(DefaultBodyLimit::max(max_body_bytes))
        .layer(axum_middleware::from_fn_with_state(
            state.clone(),
            middleware::require_auth,
        ))
        .layer(axum_middleware::from_fn_with_state(
            state.clone(),
            middleware::security_headers,
        ))
        .layer(CompressionLayer::new())
        .layer(PropagateRequestIdLayer::new(request_id.clone()))
        .layer(SetRequestIdLayer::new(request_id, MakeRequestUuid))
        .with_state(state)
}

async fn healthz() -> Json<Value> {
    Json(json!({ "status": "ok", "version": env!("CARGO_PKG_VERSION") }))
}

/// Serves requests until `shutdown` is cancelled, then stops the engine and the
/// background services.
///
/// # Errors
///
/// Returns an error if the server fails or a service task panics.
pub async fn run(
    state: AppState,
    listener: TcpListener,
    shutdown: CancellationToken,
) -> std::io::Result<()> {
    let mut tasks = JoinSet::new();
    services::start(&state, &mut tasks, &shutdown);

    let streams = state.shutdown_signal();
    let stop_streams = {
        let shutdown = shutdown.clone();
        async move {
            shutdown.cancelled().await;
            streams.cancel();
        }
    };
    let served_future = axum::serve(
        listener,
        app(state.clone()).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown.clone().cancelled_owned());
    let (served, ()) = tokio::join!(served_future, stop_streams);

    state.engine().shutdown();
    // Services also stop when the server ends on its own.
    shutdown.cancel();
    while let Some(joined) = tasks.join_next().await {
        joined.map_err(std::io::Error::other)?;
    }
    served
}
