//! HTTP API, auth, services, public pages, and the embedded editor.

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

use axum::{Json, Router, routing::get};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinSet};
use tokio_util::sync::CancellationToken;

use crate::state::AppState;

fn app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .merge(routes::router())
        .merge(ops::router())
        .with_state(state)
}

async fn healthz() -> Json<Value> {
    Json(json!({ "status": "ok", "version": env!("CARGO_PKG_VERSION") }))
}

/// Starts the services and serves requests until `shutdown` is cancelled.
///
/// # Errors
///
/// Returns an error if the server fails or a service task panics.
pub async fn run(listener: TcpListener, shutdown: CancellationToken) -> std::io::Result<()> {
    let state = AppState::default();
    let mut tasks = JoinSet::new();
    services::start(&state, &mut tasks, &shutdown);

    let served = axum::serve(listener, app(state))
        .with_graceful_shutdown(shutdown.clone().cancelled_owned())
        .await;

    // Services also stop when the server ends on its own.
    shutdown.cancel();
    while let Some(joined) = tasks.join_next().await {
        joined.map_err(std::io::Error::other)?;
    }
    served
}

#[cfg(test)]
mod tests {
    use axum::{body::Body, http::Request, http::StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;

    #[tokio::test]
    async fn healthz_reports_the_version() {
        let request = Request::get("/healthz").body(Body::empty()).unwrap();
        let response = app(AppState::default()).oneshot(request).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    }

    #[tokio::test]
    async fn run_returns_after_shutdown() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let shutdown = CancellationToken::new();
        shutdown.cancel();

        run(listener, shutdown).await.unwrap();
    }
}
