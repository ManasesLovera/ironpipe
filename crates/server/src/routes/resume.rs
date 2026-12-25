//! Public resume routes: the pages and submissions of waits and approvals.
//!
//! `GET /resume/{token}` only reads the suspension and renders a page; it never
//! claims the token or resumes a run, so link previews and repeated opens are
//! harmless. A form or approval submission claims the single-use token with the
//! engine, which makes concurrent submissions continue the run exactly once.
//!
//! Unknown, used, and expired links show separate, generic pages. None of them
//! includes the workflow name or any content from the step, so a token that is
//! wrong or already spent reveals nothing about the workflow.

use std::{collections::BTreeMap, collections::HashMap, time::Duration};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{ACCEPT, CACHE_CONTROL, CONTENT_TYPE, RETRY_AFTER},
    },
    response::{IntoResponse, Response},
    routing::get,
};
use ironpipe_core::{
    EngineError, ResumeData, RunLauncher, SuspendKind,
    store::{ClaimKey, StoreError, Suspension},
};
use ironpipe_engine::Engine;
use serde_json::{Map, Value, json};
use tower_http::timeout::TimeoutLayer;

use crate::{
    middleware::ClientIp,
    pages::{
        self,
        form::{self, FormConfig},
        html::escape,
        layout::{Branding, csp_plain, html_response, render_page},
        limit,
    },
    state::AppState,
};

/// Largest accepted resume submission body.
const RESUME_BODY_LIMIT: usize = 64 * 1024;
/// HTTP timeout for resume pages and submissions.
const RESUME_HTTP_TIMEOUT: Duration = Duration::from_secs(65);
/// Resume page views allowed per visitor in a window.
const RESUME_GET_LIMIT: usize = 120;
/// Resume submissions allowed per visitor in a window.
const RESUME_POST_LIMIT: usize = 60;
/// Length of the rate-limit window in seconds.
const RESUME_WINDOW_SECS: i64 = 60;
/// Longest token text considered at all.
const MAX_TOKEN_CHARS: usize = 128;
/// Longest approval comment accepted.
const MAX_COMMENT_CHARS: usize = 10_000;
/// Fallback form heading that does not reveal the workflow name.
const FORM_FALLBACK_HEADING: &str = "Waiting for your response";

fn unknown_heading() -> &'static str {
    "Link not found"
}

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/resume/{token}", get(show_resume).post(submit_resume))
        .layer(DefaultBodyLimit::max(RESUME_BODY_LIMIT))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            RESUME_HTTP_TIMEOUT,
        ))
}

/// Resume tokens are 32 random bytes written as 64 lowercase hex digits.
fn parse_token(raw: &str) -> Option<&str> {
    if raw.is_empty()
        || raw.len() > MAX_TOKEN_CHARS
        || !raw.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    Some(raw)
}

enum LinkState {
    Active(Box<Suspension>),
    Used,
    Expired,
    Unknown,
}

async fn lookup(state: &AppState, token: &str) -> Result<LinkState, StoreError> {
    let hash = Engine::hash_resume_token(token);
    let Some(suspension) = state
        .store()
        .find_suspension(&ClaimKey::Token(hash))
        .await?
    else {
        return Ok(LinkState::Unknown);
    };
    if suspension.claimed_at.is_some() {
        return Ok(LinkState::Used);
    }
    if suspension.cancelled_at.is_some() {
        return Ok(LinkState::Expired);
    }
    let now = state.clock().now();
    if suspension.wake_at.is_some_and(|wake_at| wake_at <= now) {
        return Ok(LinkState::Expired);
    }
    if matches!(suspension.kind, SuspendKind::Timer | SuspendKind::ChildRun) {
        // Those waits never expose a resume link; treat the token as unknown.
        return Ok(LinkState::Unknown);
    }
    Ok(LinkState::Active(Box::new(suspension)))
}

async fn active_or_response(
    state: &AppState,
    token: &str,
    json_client: bool,
) -> Result<Suspension, Response> {
    match lookup(state, token).await {
        Ok(LinkState::Active(suspension)) => Ok(*suspension),
        Ok(LinkState::Unknown) => Err(unknown_response(state, json_client).await),
        Ok(LinkState::Used) => Err(used_response(state, json_client).await),
        Ok(LinkState::Expired) => Err(expired_response(state, json_client).await),
        Err(error) => {
            tracing::error!(%error, "could not read a resume link");
            Err(internal_response(state, json_client).await)
        }
    }
}

fn rate_key(state: &AppState, action: &str, client: ClientIp) -> String {
    let instance = state.config().data_dir.to_string_lossy();
    format!("{action}:{instance}:{}", client.limiter_key())
}

fn check_rate(
    state: &AppState,
    action: &str,
    limit_per_window: usize,
    client: ClientIp,
) -> Result<(), u64> {
    limit::check(
        &rate_key(state, action, client),
        limit_per_window,
        RESUME_WINDOW_SECS,
        state.clock().now(),
    )
}

fn json_response(status: StatusCode, value: Value) -> Response {
    let mut response = (status, Json(value)).into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn json_error(status: StatusCode, code: &str, message: &str) -> Response {
    json_response(
        status,
        json!({
            "error": {
                "code": code,
                "message": message,
                "run_id": null,
                "issues": [],
            }
        }),
    )
}

async fn unknown_response(state: &AppState, json_client: bool) -> Response {
    if json_client {
        return json_error(
            StatusCode::NOT_FOUND,
            "not_found",
            "This link is not valid.",
        );
    }
    pages::error_page(
        state,
        StatusCode::NOT_FOUND,
        unknown_heading(),
        unknown_heading(),
        "This link is not valid. Check that you copied the whole address.",
    )
    .await
}

async fn used_response(state: &AppState, json_client: bool) -> Response {
    if json_client {
        return json_error(StatusCode::GONE, "link_used", "This link was already used.");
    }
    pages::error_page(
        state,
        StatusCode::GONE,
        "Link already used",
        "Link already used",
        "This link was already used, so it no longer has an effect.",
    )
    .await
}

async fn expired_response(state: &AppState, json_client: bool) -> Response {
    if json_client {
        return json_error(StatusCode::GONE, "link_expired", "This link has expired.");
    }
    pages::error_page(
        state,
        StatusCode::GONE,
        "Link expired",
        "Link expired",
        "This link has expired and no longer works.",
    )
    .await
}

async fn internal_response(state: &AppState, json_client: bool) -> Response {
    if json_client {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "The link could not be completed right now. Try again later.",
        );
    }
    pages::error_page(
        state,
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong",
        "Something went wrong",
        "The link could not be completed right now. Try again later.",
    )
    .await
}

async fn rate_limited_response(state: &AppState, wait: u64, json_client: bool) -> Response {
    let seconds = wait.max(1);
    let message = format!("Too many requests. Try again in {seconds} seconds.");
    let mut response = if json_client {
        json_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", &message)
    } else {
        pages::error_page(
            state,
            StatusCode::TOO_MANY_REQUESTS,
            "Too many requests",
            "Too many requests",
            &message,
        )
        .await
    };
    if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
        response.headers_mut().insert(RETRY_AFTER, value);
    }
    response
}

fn html_page(branding: &Branding, title: &str, body: &str, status: StatusCode) -> Response {
    let page = render_page(branding, title, body, &[]);
    html_response(status, page, &csp_plain("'none'"), false)
}

fn confirmation_page(branding: &Branding, heading: &str, message: &str) -> Response {
    let body = format!(
        "<section class=\"card\"><h1>{}</h1><p class=\"description\">{}</p></section>",
        escape(heading),
        escape(message)
    );
    html_page(branding, heading, &body, StatusCode::OK)
}

fn media_type(headers: &HeaderMap) -> String {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn is_json_media(media: &str) -> bool {
    media == "application/json" || media.ends_with("+json")
}

fn prefers_json(headers: &HeaderMap) -> bool {
    if is_json_media(&media_type(headers)) {
        return true;
    }
    headers
        .get(ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|accept| accept.to_ascii_lowercase().contains("application/json"))
}

struct ApprovalView {
    message: String,
    details: String,
    allow_comment: bool,
    approve_label: String,
    reject_label: String,
    expires_at: Option<String>,
}

impl ApprovalView {
    fn parse(page: &Value) -> Self {
        let text = |key: &str| -> String {
            page.get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_default()
        };
        let message = {
            let text = text("message");
            if text.trim().is_empty() {
                "Approval needed".to_owned()
            } else {
                text
            }
        };
        let approve_label = {
            let text = text("approve_label");
            let trimmed = text.trim();
            if trimmed.is_empty() {
                "Approve".to_owned()
            } else {
                trimmed.to_owned()
            }
        };
        let reject_label = {
            let text = text("reject_label");
            let trimmed = text.trim();
            if trimmed.is_empty() {
                "Reject".to_owned()
            } else {
                trimmed.to_owned()
            }
        };
        Self {
            message,
            details: text("details"),
            allow_comment: page
                .get("allow_comment")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            approve_label,
            reject_label,
            expires_at: page
                .get("expires_at")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }
    }
}

fn render_approval(token: &str, view: &ApprovalView, comment: &str, error: Option<&str>) -> String {
    let mut html = String::new();
    html.push_str("<section class=\"card\">\n<h1>");
    html.push_str(&escape(&view.message));
    html.push_str("</h1>\n");
    if !view.details.trim().is_empty() {
        html.push_str("<p class=\"description\">");
        html.push_str(&escape(&view.details));
        html.push_str("</p>\n");
    }
    if let Some(message) = error {
        html.push_str("<div class=\"alert\" role=\"alert\"><p>");
        html.push_str(&escape(message));
        html.push_str("</p></div>\n");
    }
    if let Some(expires) = &view.expires_at {
        html.push_str("<p class=\"description\">This link expires at ");
        html.push_str(&escape(expires));
        html.push_str(".</p>\n");
    }
    html.push_str("<form method=\"post\" action=\"/resume/");
    html.push_str(&escape(token));
    html.push_str("\">\n");
    if view.allow_comment {
        html.push_str(
            "<div class=\"field\">\n<label for=\"comment\">Comment (optional)</label>\n\
             <textarea id=\"comment\" name=\"comment\" maxlength=\"",
        );
        html.push_str(&MAX_COMMENT_CHARS.to_string());
        html.push_str("\">");
        html.push_str(&escape(comment));
        html.push_str("</textarea>\n</div>\n");
    }
    html.push_str(
        "<div class=\"actions\">\n<button type=\"submit\" name=\"decision\" value=\"approved\">",
    );
    html.push_str(&escape(&view.approve_label));
    html.push_str("</button>\n<button type=\"submit\" name=\"decision\" value=\"rejected\" class=\"secondary\">");
    html.push_str(&escape(&view.reject_label));
    html.push_str("</button>\n</div>\n</form>\n</section>");
    html
}

fn render_webhook_page(page: &Value) -> (String, String) {
    let raw_title = page
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("Waiting for a webhook call");
    let title = raw_title.to_owned();
    let description = page
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut html = String::new();
    html.push_str("<section class=\"card\">\n<h1>");
    html.push_str(&escape(&title));
    html.push_str("</h1>\n");
    if !description.trim().is_empty() {
        html.push_str("<p class=\"description\">");
        html.push_str(&escape(description));
        html.push_str("</p>\n");
    }
    html.push_str(
        "<p class=\"description\">This step continues when this address receives a POST \
         request with its data. Opening this page does not change anything.</p>\n</section>",
    );
    (title, html)
}

fn form_values(config: &FormConfig) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for field in &config.fields {
        let value = if field.kind == form::FieldKind::Hidden {
            field.default_value.clone().unwrap_or_default()
        } else {
            String::new()
        };
        values.insert(field.key.clone(), value);
    }
    values
}

fn parse_form_body(body: &Bytes) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for (key, value) in url::form_urlencoded::parse(body) {
        values.insert(key.into_owned(), value.into_owned());
    }
    values
}

fn parse_webhook_body(headers: &HeaderMap, body: &Bytes) -> Result<Value, &'static str> {
    if body.is_empty() {
        return Ok(Value::Null);
    }
    let media = media_type(headers);
    if is_json_media(&media) {
        return serde_json::from_slice::<Value>(body)
            .map_err(|_| "The request body is not valid JSON.");
    }
    if media == "application/x-www-form-urlencoded" {
        let mut map = Map::new();
        for (key, value) in url::form_urlencoded::parse(body) {
            map.insert(key.into_owned(), Value::String(value.into_owned()));
        }
        return Ok(Value::Object(map));
    }
    if media.starts_with("text/") {
        return std::str::from_utf8(body)
            .map(|text| Value::String(text.to_owned()))
            .map_err(|_| "The request body is not valid UTF-8 text.");
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(value) => Ok(value),
        Err(_) => std::str::from_utf8(body)
            .map(|text| Value::String(text.to_owned()))
            .map_err(|_| "Send JSON, form fields, or UTF-8 text."),
    }
}

async fn show_resume(
    State(state): State<AppState>,
    Path(raw_token): Path<String>,
    client: ClientIp,
) -> Response {
    if let Err(wait) = check_rate(&state, "resume-get", RESUME_GET_LIMIT, client) {
        return rate_limited_response(&state, wait, false).await;
    }
    let Some(token) = parse_token(&raw_token) else {
        return unknown_response(&state, false).await;
    };
    let suspension = match active_or_response(&state, token, false).await {
        Ok(suspension) => suspension,
        Err(response) => return response,
    };
    let branding = Branding::load_or_default(&state).await;
    match suspension.kind {
        SuspendKind::Approval => {
            let view = ApprovalView::parse(&suspension.page);
            let body = render_approval(token, &view, "", None);
            html_page(&branding, &view.message, &body, StatusCode::OK)
        }
        SuspendKind::Form => {
            let config = FormConfig::parse(&suspension.page);
            let heading = config.heading(&branding, FORM_FALLBACK_HEADING);
            let action = format!("/resume/{token}");
            let values = form_values(&config);
            let body =
                form::render_form(&config, &heading, &action, &values, &BTreeMap::new(), None);
            html_page(&branding, &heading, &body, StatusCode::OK)
        }
        SuspendKind::Webhook => {
            let (title, body) = render_webhook_page(&suspension.page);
            html_page(&branding, &title, &body, StatusCode::OK)
        }
        SuspendKind::Timer | SuspendKind::ChildRun => unknown_response(&state, false).await,
    }
}

async fn submit_resume(
    State(state): State<AppState>,
    Path(raw_token): Path<String>,
    client: ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let json_hint = prefers_json(&headers);
    if let Err(wait) = check_rate(&state, "resume-post", RESUME_POST_LIMIT, client) {
        return rate_limited_response(&state, wait, json_hint).await;
    }
    let Some(token) = parse_token(&raw_token) else {
        return unknown_response(&state, json_hint).await;
    };
    let suspension = match active_or_response(&state, token, json_hint).await {
        Ok(suspension) => suspension,
        Err(response) => return response,
    };
    match suspension.kind {
        SuspendKind::Approval => submit_approval(&state, token, &suspension, &headers, &body).await,
        SuspendKind::Form => submit_form(&state, token, &suspension, &body).await,
        SuspendKind::Webhook => submit_webhook(&state, token, &suspension, &headers, &body).await,
        SuspendKind::Timer | SuspendKind::ChildRun => unknown_response(&state, json_hint).await,
    }
}

async fn conflict_response(state: &AppState, token: &str, json_client: bool) -> Response {
    match lookup(state, token).await {
        Ok(LinkState::Used) => used_response(state, json_client).await,
        Ok(LinkState::Expired) => expired_response(state, json_client).await,
        Ok(LinkState::Unknown) => unknown_response(state, json_client).await,
        Ok(LinkState::Active(_)) => used_response(state, json_client).await,
        Err(error) => {
            tracing::error!(%error, "could not read a resume link after a conflict");
            internal_response(state, json_client).await
        }
    }
}

async fn submit_approval(
    state: &AppState,
    token: &str,
    suspension: &Suspension,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let view = ApprovalView::parse(&suspension.page);
    let json_client = prefers_json(headers);
    let media = media_type(headers);
    let (decision, raw_comment) = if is_json_media(&media) {
        let Ok(value) = serde_json::from_slice::<Value>(body) else {
            return json_error(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                "The request body is not valid JSON.",
            );
        };
        let Some(object) = value.as_object() else {
            return json_error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_decision",
                "Choose approved or rejected.",
            );
        };
        let decision = object
            .get("decision")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let comment = match object.get("comment") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(text)) => text.clone(),
            Some(_) => {
                return json_error(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid_comment",
                    "The comment must be text.",
                );
            }
        };
        (decision, comment)
    } else {
        let mut submitted = parse_form_body(body);
        (
            submitted
                .remove("decision")
                .unwrap_or_default()
                .trim()
                .to_owned(),
            submitted.remove("comment").unwrap_or_default(),
        )
    };

    if !matches!(decision.as_str(), "approved" | "rejected") {
        let message = format!("Choose {} or {}.", view.approve_label, view.reject_label);
        if json_client {
            return json_error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_decision",
                &message,
            );
        }
        let branding = Branding::load_or_default(state).await;
        let page = render_approval(token, &view, &raw_comment, Some(&message));
        return html_page(
            &branding,
            &view.message,
            &page,
            StatusCode::UNPROCESSABLE_ENTITY,
        );
    }
    if raw_comment.chars().count() > MAX_COMMENT_CHARS {
        let message = format!("Use at most {MAX_COMMENT_CHARS} characters in the comment.");
        if json_client {
            return json_error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_comment",
                &message,
            );
        }
        let branding = Branding::load_or_default(state).await;
        let page = render_approval(token, &view, &raw_comment, Some(&message));
        return html_page(
            &branding,
            &view.message,
            &page,
            StatusCode::UNPROCESSABLE_ENTITY,
        );
    }

    let comment = if view.allow_comment {
        let trimmed = raw_comment.trim();
        if trimmed.is_empty() {
            Value::Null
        } else {
            Value::String(trimmed.to_owned())
        }
    } else {
        Value::Null
    };
    let submitted = json!({ "decision": decision, "comment": comment });
    match state
        .engine()
        .resume(suspension.id, ResumeData::Submitted(submitted))
        .await
    {
        Ok(()) => {
            if json_client {
                json_response(StatusCode::OK, json!({ "ok": true, "decision": decision }))
            } else {
                let branding = Branding::load_or_default(state).await;
                let (heading, message) = if decision == "approved" {
                    ("Approved", "The workflow will continue.")
                } else {
                    ("Rejected", "The workflow will continue.")
                };
                confirmation_page(&branding, heading, message)
            }
        }
        Err(EngineError::Conflict(_)) => conflict_response(state, token, json_client).await,
        Err(EngineError::NotFound(_)) => unknown_response(state, json_client).await,
        Err(EngineError::ShuttingDown) => {
            if json_client {
                json_error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "shutting_down",
                    "The server is stopping. Try again in a moment.",
                )
            } else {
                pages::error_page(
                    state,
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Try again",
                    "Try again in a moment",
                    "The server is stopping and cannot continue the workflow right now.",
                )
                .await
            }
        }
        Err(error) => {
            tracing::error!(%error, "could not continue an approval from its resume link");
            internal_response(state, json_client).await
        }
    }
}

async fn submit_form(
    state: &AppState,
    token: &str,
    suspension: &Suspension,
    body: &Bytes,
) -> Response {
    let branding = Branding::load_or_default(state).await;
    let config = FormConfig::parse(&suspension.page);
    let heading = config.heading(&branding, FORM_FALLBACK_HEADING);
    let action = format!("/resume/{token}");
    let submitted = parse_form_body(body);
    if submitted
        .get(form::HONEYPOT_FIELD)
        .is_some_and(|value| !value.trim().is_empty())
    {
        return confirmation_page(
            &branding,
            &heading,
            "Thank you. The workflow will continue.",
        );
    }
    let validation = form::validate(&config, &submitted);
    if !validation.errors.is_empty() {
        let page = form::render_form(
            &config,
            &heading,
            &action,
            &validation.values,
            &validation.errors,
            None,
        );
        return html_page(&branding, &heading, &page, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let Some(item) = validation.item else {
        return internal_response(state, false).await;
    };
    match state
        .engine()
        .resume(suspension.id, ResumeData::Submitted(Value::Object(item)))
        .await
    {
        Ok(()) => confirmation_page(
            &branding,
            &heading,
            "Thank you. The workflow will continue.",
        ),
        Err(EngineError::Conflict(_)) => conflict_response(state, token, false).await,
        Err(EngineError::NotFound(_)) => unknown_response(state, false).await,
        Err(EngineError::ShuttingDown) => {
            pages::error_page(
                state,
                StatusCode::SERVICE_UNAVAILABLE,
                "Try again",
                "Try again in a moment",
                "The server is stopping and cannot continue the workflow right now.",
            )
            .await
        }
        Err(error) => {
            tracing::error!(%error, "could not continue a form wait from its resume link");
            internal_response(state, false).await
        }
    }
}

async fn submit_webhook(
    state: &AppState,
    token: &str,
    suspension: &Suspension,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let value = match parse_webhook_body(headers, body) {
        Ok(value) => value,
        Err(message) => {
            return json_error(StatusCode::BAD_REQUEST, "invalid_body", message);
        }
    };
    match state
        .engine()
        .resume(suspension.id, ResumeData::Submitted(value))
        .await
    {
        Ok(()) => json_response(StatusCode::OK, json!({ "ok": true })),
        Err(EngineError::Conflict(_)) => conflict_response(state, token, true).await,
        Err(EngineError::NotFound(_)) => unknown_response(state, true).await,
        Err(EngineError::ShuttingDown) => json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "shutting_down",
            "The server is stopping. Try again in a moment.",
        ),
        Err(error) => {
            tracing::error!(%error, "could not continue a webhook wait from its resume link");
            internal_response(state, true).await
        }
    }
}
