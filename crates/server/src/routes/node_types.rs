//! Routes of the `node_types` API area.

use axum::{Json, Router, extract::State, routing::get};
use ironpipe_core::NodeDescriptor;

use crate::state::AppState;

pub(crate) fn router() -> Router<AppState> {
    Router::new().route("/api/node-types", get(list))
}

async fn list(State(state): State<AppState>) -> Json<Vec<NodeDescriptor>> {
    Json(state.registry().descriptors().cloned().collect())
}
