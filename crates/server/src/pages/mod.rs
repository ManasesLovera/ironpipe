//! Server-rendered public pages.
//!
//! The layout, escaping, branding, rate limiting, and trigger lookup here are shared
//! by the form, chat, and resume pages.

pub(crate) mod agent_chat;
pub(crate) mod chat;
pub(crate) mod form;
pub(crate) mod html;
pub(crate) mod layout;
pub(crate) mod limit;
pub(crate) mod trigger;

use axum::{http::StatusCode, response::Response};

use crate::state::AppState;

use self::layout::{Branding, csp_plain, html_response, render_page};

/// Renders a simple public error page inside the shared layout.
pub(crate) async fn error_page(
    state: &AppState,
    status: StatusCode,
    title: &str,
    heading: &str,
    message: &str,
) -> Response {
    let branding = Branding::load_or_default(state).await;
    let body = format!(
        "<section class=\"card\"><h1>{}</h1><p class=\"description\" role=\"alert\">{}</p></section>",
        html::escape(heading),
        html::escape(message)
    );
    let page = render_page(&branding, title, &body, &[]);
    html_response(status, page, &csp_plain("'none'"), false)
}

/// Renders the standard public "not found" page.
pub(crate) async fn not_found(state: &AppState) -> Response {
    error_page(
        state,
        StatusCode::NOT_FOUND,
        "Page not found",
        "Page not found",
        "This page does not exist or is no longer available.",
    )
    .await
}
