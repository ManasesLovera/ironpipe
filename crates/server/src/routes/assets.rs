//! The embedded web editor.

use axum::Router;
use rust_embed::RustEmbed;

use crate::state::AppState;

/// The built editor. Empty when `web/dist` had not been built.
#[derive(RustEmbed)]
#[folder = "../../web/dist"]
#[allow(dead_code, reason = "nothing serves the files yet")]
struct WebAssets;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
}
