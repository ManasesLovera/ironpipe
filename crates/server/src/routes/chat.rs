//! Public chat routes: page, message endpoint, SSE stream, shared password,
//! session cookies, and the embeddable widget script.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use axum::{
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{CACHE_CONTROL, CONTENT_TYPE, LOCATION, ORIGIN, RETRY_AFTER, SET_COOKIE},
    },
    response::{IntoResponse, Response},
    routing::get,
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use futures_util::{Stream, stream};
use hmac::{Hmac, KeyInit, Mac};
use ironpipe_core::{
    CredentialResolver, Item, RunEvent, RunEventKind, RunHandle, RunId, RunLauncher, RunMode,
    RunRequest, RunStatus, WorkflowId, broadcast,
    store::{ChatMessage, ChatRole, StoreError, TriggerKind},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq as _;
use zeroize::Zeroizing;

use crate::{
    error::ApiError,
    middleware::{ClientIp, same_origin},
    pages::{
        self,
        chat::{self, ChatAccess, ChatConfig},
        error_page,
        form::HONEYPOT_FIELD,
        html::escape_json_for_stream,
        layout::{
            Branding, csp_plain, csp_scripted, html_response, render_page, render_page_with_class,
        },
        limit, not_found,
        trigger::{self, ResolvedTrigger},
    },
    state::AppState,
};

/// Largest accepted chat message request body.
const CHAT_BODY_LIMIT: usize = 16 * 1024;
/// Longest chat message in characters.
const MAX_MESSAGE_CHARS: usize = 4_000;
/// Messages accepted per visitor, chat, and window.
const CHAT_MESSAGE_LIMIT: usize = 20;
/// Window for message rate limiting in seconds.
const CHAT_MESSAGE_WINDOW_SECS: i64 = 60;
/// Password attempts allowed per visitor, chat, and window.
const UNLOCK_LIMIT: usize = 5;
/// Window for password rate limiting in seconds.
const UNLOCK_WINDOW_SECS: i64 = 60;
/// Number of stored messages read to show history.
const HISTORY_LIMIT: u32 = 1_000;
/// Read the whole session when checking whether a run wrote its own messages.
const DEDUPE_SNAPSHOT_LIMIT: u32 = u32::MAX;
/// Lifetime of an in-memory completed chat turn.
const TURN_TTL: Duration = Duration::from_secs(3600);
/// Most chat turns kept in memory.
const MAX_TURNS: usize = 2_048;
/// Heartbeat between server-sent event comments.
const SSE_HEARTBEAT: Duration = Duration::from_secs(15);
/// How long a no-script form submission waits for its reply.
const FALLBACK_WAIT: Duration = Duration::from_secs(60);
/// HTTP timeout for chat pages and message requests.
const CHAT_HTTP_TIMEOUT: Duration = Duration::from_secs(65);
/// User-facing error when the workflow fails.
const REPLY_FAILED: &str = "The message could not be answered. Try again.";

type SessionKey = (WorkflowId, String);

struct TurnState {
    buffer: String,
    outcome: Option<TurnOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TurnOutcome {
    Reply(String),
    Error(String),
}

struct Turn {
    run_id: RunId,
    state: Mutex<TurnState>,
    notify: broadcast::Sender<()>,
    created: Instant,
}

impl Turn {
    fn new(run_id: RunId) -> Self {
        let (notify, _) = broadcast::channel(32);
        Self {
            run_id,
            state: Mutex::new(TurnState {
                buffer: String::new(),
                outcome: None,
            }),
            notify,
            created: Instant::now(),
        }
    }

    fn append(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.outcome.is_some() {
                return;
            }
            state.buffer.push_str(text);
        }
        let _ = self.notify.send(());
    }

    fn snapshot(&self) -> (String, Option<TurnOutcome>) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        (state.buffer.clone(), state.outcome.clone())
    }

    fn finish(&self, outcome: TurnOutcome) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.outcome.is_some() {
                return;
            }
            state.outcome = Some(outcome);
        }
        let _ = self.notify.send(());
    }
}

#[derive(Default)]
struct SessionEntry {
    turn: Option<Arc<Turn>>,
    busy: bool,
}

fn sessions() -> &'static Mutex<HashMap<SessionKey, SessionEntry>> {
    static SESSIONS: OnceLock<Mutex<HashMap<SessionKey, SessionEntry>>> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

struct BusyGuard {
    key: SessionKey,
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        let mut map = sessions().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = map.get_mut(&self.key) {
            entry.busy = false;
        }
    }
}

fn begin_turn(
    workflow_id: WorkflowId,
    session: &str,
    run_id: RunId,
) -> Result<(Arc<Turn>, BusyGuard), ()> {
    let key = (workflow_id, session.to_owned());
    let now = Instant::now();
    let mut map = sessions().lock().unwrap_or_else(PoisonError::into_inner);
    if map.len() >= MAX_TURNS {
        map.retain(|_, entry| {
            entry.busy
                || entry
                    .turn
                    .as_ref()
                    .is_some_and(|turn| now.duration_since(turn.created) < TURN_TTL)
        });
        if map.len() >= MAX_TURNS {
            map.clear();
        }
    }
    let entry = map.entry(key.clone()).or_default();
    if entry.busy {
        return Err(());
    }
    entry.busy = true;
    let turn = Arc::new(Turn::new(run_id));
    entry.turn = Some(Arc::clone(&turn));
    Ok((turn, BusyGuard { key }))
}

fn find_turn(workflow_id: WorkflowId, session: &str, run_id: Option<RunId>) -> Option<Arc<Turn>> {
    let map = sessions().lock().unwrap_or_else(PoisonError::into_inner);
    let turn = map.get(&(workflow_id, session.to_owned()))?.turn.clone()?;
    if run_id.is_some_and(|run_id| run_id != turn.run_id) {
        return None;
    }
    Some(turn)
}

pub(crate) fn router() -> axum::Router<AppState> {
    axum::Router::new().route("/chat/{*rest}", get(chat_get).post(chat_post))
}

fn timeout_response() -> Response {
    StatusCode::REQUEST_TIMEOUT.into_response()
}

async fn with_timeout(future: impl std::future::Future<Output = Response>) -> Response {
    match tokio::time::timeout(CHAT_HTTP_TIMEOUT, future).await {
        Ok(response) => response,
        Err(_) => timeout_response(),
    }
}

async fn chat_get(
    State(state): State<AppState>,
    Path(raw): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    jar: CookieJar,
) -> Response {
    let rest = normalize_path(&raw);
    if let Some(path) = rest.strip_suffix("/chat.js") {
        let path = normalize_path(path);
        return with_timeout(chat_script(state, path)).await;
    }
    if let Some(path) = rest.strip_suffix("/embed.js") {
        let path = normalize_path(path);
        return with_timeout(embed_script(state, path)).await;
    }
    if let Some(path) = rest.strip_suffix("/events") {
        let path = normalize_path(path);
        return events(state, path, query, jar).await;
    }
    with_timeout(show_chat(state, rest, query, jar)).await
}

async fn chat_post(
    State(state): State<AppState>,
    Path(raw): Path<String>,
    client: ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    body: Bytes,
) -> Response {
    if body.len() > CHAT_BODY_LIMIT {
        return ApiError::body_too_large().into_response();
    }
    let rest = normalize_path(&raw);
    if let Some(path) = rest.strip_suffix("/message") {
        let path = normalize_path(path);
        return with_timeout(post_message(state, path, client, headers, jar, body)).await;
    }
    if let Some(path) = rest.strip_suffix("/unlock") {
        let path = normalize_path(path);
        return with_timeout(unlock(state, path, client, headers, body)).await;
    }
    if let Some(path) = rest.strip_suffix("/new") {
        let path = normalize_path(path);
        return with_timeout(new_conversation(state, path, headers, jar)).await;
    }
    with_timeout(post_message(state, rest, client, headers, jar, body)).await
}

fn normalize_path(raw: &str) -> String {
    raw.trim_matches('/').to_owned()
}

fn base_path(path: &str) -> String {
    format!("/chat/{path}")
}

fn cookie_suffix(workflow_id: WorkflowId, path: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"ironpipe.chat.cookie.v1:");
    hasher.update(workflow_id.to_string().as_bytes());
    hasher.update(b":");
    hasher.update(path.as_bytes());
    hex::encode(&hasher.finalize()[..8])
}

fn session_cookie_name(workflow_id: WorkflowId, path: &str) -> String {
    format!("ironpipe_chat_s_{}", cookie_suffix(workflow_id, path))
}

fn access_cookie_name(workflow_id: WorkflowId, path: &str) -> String {
    format!("ironpipe_chat_a_{}", cookie_suffix(workflow_id, path))
}

fn valid_session_id(session: &str) -> bool {
    !session.is_empty()
        && session.len() <= 128
        && session
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn read_session(jar: &CookieJar, resolved: &ResolvedTrigger, path: &str) -> Option<String> {
    let name = session_cookie_name(resolved.workflow_id, path);
    jar.get(&name)
        .map(|cookie| cookie.value().to_owned())
        .filter(|value| valid_session_id(value))
}

fn cross_site_embed(state: &AppState, config: &ChatConfig) -> bool {
    !config.allowed_origins.is_empty() && state.config().cookie_secure()
}

fn build_cookie(
    state: &AppState,
    name: String,
    value: String,
    path: String,
    max_age_secs: i64,
    cross_site: bool,
) -> Cookie<'static> {
    let same_site = if cross_site {
        SameSite::None
    } else {
        SameSite::Lax
    };
    let mut builder = Cookie::build((name, value))
        .path(path)
        .http_only(true)
        .same_site(same_site)
        .secure(state.config().cookie_secure() || cross_site);
    if let Ok(max_age) = std::time::Duration::from_secs(max_age_secs.max(0) as u64).try_into() {
        builder = builder.max_age(max_age);
    }
    builder.build()
}

fn session_cookie(
    state: &AppState,
    resolved: &ResolvedTrigger,
    path: &str,
    session: &str,
    cross_site: bool,
) -> Cookie<'static> {
    build_cookie(
        state,
        session_cookie_name(resolved.workflow_id, path),
        session.to_owned(),
        base_path(path),
        30 * 24 * 60 * 60,
        cross_site,
    )
}

fn access_cookie(
    state: &AppState,
    resolved: &ResolvedTrigger,
    path: &str,
    token: &str,
    cross_site: bool,
) -> Cookie<'static> {
    build_cookie(
        state,
        access_cookie_name(resolved.workflow_id, path),
        token.to_owned(),
        base_path(path),
        30 * 24 * 60 * 60,
        cross_site,
    )
}

fn with_cookie(mut response: Response, cookie: Cookie<'_>) -> Response {
    if let Ok(value) = HeaderValue::from_str(&cookie.to_string()) {
        response.headers_mut().append(SET_COOKIE, value);
    }
    response
}

fn redirect_to(location: &str) -> Response {
    match HeaderValue::from_str(location) {
        Ok(value) => {
            let mut response = StatusCode::SEE_OTHER.into_response();
            let headers = response.headers_mut();
            headers.insert(LOCATION, value);
            headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(_) => error_response(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "The request could not be redirected. Try again.",
        ),
    }
}

fn error_response(status: StatusCode, code: &str, message: &str) -> Response {
    ApiError::new(status, code, message).into_response()
}

fn origin_allowed(state: &AppState, config: &ChatConfig, headers: &HeaderMap) -> bool {
    let Some(value) = headers.get(ORIGIN) else {
        return true;
    };
    let Ok(origin) = value.to_str() else {
        return false;
    };
    same_origin(&state.config().public_url, origin) || config.allows_origin(origin)
}

async fn resolve_chat(state: &AppState, path: &str) -> Result<Option<ResolvedTrigger>, Response> {
    match trigger::resolve(state, TriggerKind::Chat, path, "trigger.chat").await {
        Ok(resolved) => Ok(resolved),
        Err(error) => {
            tracing::error!(%error, "could not read a chat trigger");
            Err(error_page(
                state,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Chat unavailable",
                "Chat unavailable",
                "The chat could not be loaded. Try again later.",
            )
            .await)
        }
    }
}

enum AccessCheck {
    Allowed,
    Denied,
    Unavailable,
}

async fn chat_password(state: &AppState, credential_id: &str) -> Option<Zeroizing<String>> {
    let credential_id = credential_id.trim();
    if credential_id.is_empty() {
        return None;
    }
    let resolver: &dyn CredentialResolver = state.secrets().as_ref();
    match resolver.get(credential_id).await {
        Ok(credential) => credential
            .field("token")
            .filter(|token| !token.is_empty())
            .map(|token| Zeroizing::new(token.to_owned())),
        Err(_) => {
            tracing::warn!("could not load the chat password credential");
            None
        }
    }
}

fn constant_time_eq(first: &str, second: &str) -> bool {
    let a = Sha256::digest(first.as_bytes());
    let b = Sha256::digest(second.as_bytes());
    bool::from(a.as_slice().ct_eq(b.as_slice()))
}

fn access_token(secret: &str, workflow_id: WorkflowId, path: &str) -> String {
    let mut mac = match Hmac::<Sha256>::new_from_slice(secret.as_bytes()) {
        Ok(mac) => mac,
        Err(_) => return String::new(),
    };
    mac.update(b"ironpipe.chat.access.v1:");
    mac.update(workflow_id.to_string().as_bytes());
    mac.update(b":");
    mac.update(path.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

fn verify_access_token(secret: &str, workflow_id: WorkflowId, path: &str, token: &str) -> bool {
    let expected = access_token(secret, workflow_id, path);
    !expected.is_empty() && constant_time_eq(&expected, token)
}

async fn check_access(
    state: &AppState,
    resolved: &ResolvedTrigger,
    config: &ChatConfig,
    path: &str,
    jar: &CookieJar,
) -> AccessCheck {
    let ChatAccess::Password { credential_id } = &config.access else {
        return AccessCheck::Allowed;
    };
    let Some(secret) = chat_password(state, credential_id).await else {
        return AccessCheck::Unavailable;
    };
    let name = access_cookie_name(resolved.workflow_id, path);
    let Some(token) = jar.get(&name).map(|cookie| cookie.value().to_owned()) else {
        return AccessCheck::Denied;
    };
    if verify_access_token(&secret, resolved.workflow_id, path, &token) {
        AccessCheck::Allowed
    } else {
        AccessCheck::Denied
    }
}

async fn show_chat(
    state: AppState,
    path: String,
    query: HashMap<String, String>,
    jar: CookieJar,
) -> Response {
    let path = normalize_path(&path);
    let resolved = match resolve_chat(&state, &path).await {
        Ok(Some(resolved)) => resolved,
        Ok(None) => return not_found(&state).await,
        Err(response) => return response,
    };
    let config = ChatConfig::parse(&resolved.params);
    let branding = Branding::load_or_default(&state).await;
    let heading = config.heading(&branding, &resolved.workflow_name);
    let base = base_path(&path);

    match check_access(&state, &resolved, &config, &path, &jar).await {
        AccessCheck::Unavailable => {
            return error_page(
                &state,
                StatusCode::SERVICE_UNAVAILABLE,
                &heading,
                &heading,
                "This chat is not available right now.",
            )
            .await;
        }
        AccessCheck::Denied => {
            let action = format!("{base}/unlock");
            let body = chat::render_unlock(&heading, &action, None);
            let page = render_page(&branding, &heading, &body, &[]);
            return html_response(
                StatusCode::OK,
                page,
                &csp_plain(&config.frame_ancestors()),
                !config.allowed_origins.is_empty(),
            );
        }
        AccessCheck::Allowed => {}
    }

    let cross_site = cross_site_embed(&state, &config);
    let (session, new_cookie) = match read_session(&jar, &resolved, &path) {
        Some(session) => (session, None),
        None => {
            let session = crate::auth::random_token();
            let cookie = session_cookie(&state, &resolved, &path, &session, cross_site);
            (session, Some(cookie))
        }
    };
    let history = match state
        .store()
        .last_messages(resolved.workflow_id, &session, HISTORY_LIMIT)
        .await
    {
        Ok(messages) => messages,
        Err(error) => {
            tracing::error!(%error, "could not load chat history");
            return error_page(
                &state,
                StatusCode::INTERNAL_SERVER_ERROR,
                &heading,
                &heading,
                "The chat history could not be loaded. Try again later.",
            )
            .await;
        }
    };
    let error = query
        .get("error")
        .map(String::as_str)
        .and_then(|code| match code {
            "send_failed" => Some("Your message could not be sent. Try again."),
            "busy" => Some("Wait for the reply before sending another message."),
            "timeout" => Some("The reply took too long. Try again."),
            "rate" => Some("Too many messages. Wait a moment and try again."),
            _ => None,
        });
    let body = chat::render_chat(&heading, &base, &config, &history, error);
    let script = format!("{base}/chat.js");
    let scripts = [script.as_str()];
    let page = render_page_with_class(&branding, &heading, &body, &scripts, "page chat-page");
    let csp = csp_scripted(&config.frame_ancestors());
    let mut response = html_response(
        StatusCode::OK,
        page,
        &csp,
        !config.allowed_origins.is_empty(),
    );
    if let Some(cookie) = new_cookie {
        response = with_cookie(response, cookie);
    }
    response
}

async fn unlock(
    state: AppState,
    path: String,
    client: ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = normalize_path(&path);
    let resolved = match resolve_chat(&state, &path).await {
        Ok(Some(resolved)) => resolved,
        Ok(None) => return not_found(&state).await,
        Err(response) => return response,
    };
    let config = ChatConfig::parse(&resolved.params);
    let branding = Branding::load_or_default(&state).await;
    let heading = config.heading(&branding, &resolved.workflow_name);
    let base = base_path(&path);
    let action = format!("{base}/unlock");
    let frame_csp = csp_plain(&config.frame_ancestors());
    let allow_framing = !config.allowed_origins.is_empty();
    if !origin_allowed(&state, &config, &headers) {
        return error_page(
            &state,
            StatusCode::FORBIDDEN,
            &heading,
            &heading,
            "Requests from other origins are not allowed.",
        )
        .await;
    }
    let ChatAccess::Password { credential_id } = &config.access else {
        return redirect_to(&base);
    };
    let Some(secret) = chat_password(&state, credential_id).await else {
        return error_page(
            &state,
            StatusCode::SERVICE_UNAVAILABLE,
            &heading,
            &heading,
            "This chat is not available right now.",
        )
        .await;
    };
    let rate_key = format!(
        "chat_unlock:{}:{}:{}",
        resolved.workflow_id,
        path,
        client.limiter_key()
    );
    if let Err(wait) = limit::check(
        &rate_key,
        UNLOCK_LIMIT,
        UNLOCK_WINDOW_SECS,
        state.clock().now(),
    ) {
        let message = format!("Too many attempts. Try again in {} seconds.", wait.max(1));
        let body = chat::render_unlock(&heading, &action, Some(&message));
        let page = render_page(&branding, &heading, &body, &[]);
        let mut response = html_response(
            StatusCode::TOO_MANY_REQUESTS,
            page,
            &frame_csp,
            allow_framing,
        );
        if let Ok(value) = HeaderValue::from_str(&wait.max(1).to_string()) {
            response.headers_mut().insert(RETRY_AFTER, value);
        }
        return response;
    }
    let mut submitted = HashMap::new();
    for (key, value) in url::form_urlencoded::parse(&body) {
        submitted.insert(key.into_owned(), value.into_owned());
    }
    let candidate = submitted.get("password").map(String::as_str).unwrap_or("");
    if !constant_time_eq(&secret, candidate) {
        let body = chat::render_unlock(
            &heading,
            &action,
            Some("That password is not correct. Try again."),
        );
        let page = render_page(&branding, &heading, &body, &[]);
        return html_response(StatusCode::UNAUTHORIZED, page, &frame_csp, allow_framing);
    }
    limit::clear(&rate_key);
    let token = access_token(&secret, resolved.workflow_id, &path);
    let cross_site = cross_site_embed(&state, &config);
    let cookie = access_cookie(&state, &resolved, &path, &token, cross_site);
    with_cookie(redirect_to(&base), cookie)
}

async fn new_conversation(
    state: AppState,
    path: String,
    headers: HeaderMap,
    jar: CookieJar,
) -> Response {
    let path = normalize_path(&path);
    let resolved = match resolve_chat(&state, &path).await {
        Ok(Some(resolved)) => resolved,
        Ok(None) => return not_found(&state).await,
        Err(response) => return response,
    };
    let config = ChatConfig::parse(&resolved.params);
    if !origin_allowed(&state, &config, &headers) {
        return error_response(
            StatusCode::FORBIDDEN,
            "origin_mismatch",
            "Requests from other origins are not allowed.",
        );
    }
    match check_access(&state, &resolved, &config, &path, &jar).await {
        AccessCheck::Allowed => {}
        AccessCheck::Denied => {
            return error_response(
                StatusCode::UNAUTHORIZED,
                "password_required",
                "Enter the shared password to use this chat.",
            );
        }
        AccessCheck::Unavailable => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "chat_unavailable",
                "This chat is not available right now.",
            );
        }
    }
    let session = crate::auth::random_token();
    let cross_site = cross_site_embed(&state, &config);
    let cookie = session_cookie(&state, &resolved, &path, &session, cross_site);
    with_cookie(StatusCode::NO_CONTENT.into_response(), cookie)
}

async fn post_message(
    state: AppState,
    path: String,
    client: ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    body: Bytes,
) -> Response {
    let path = normalize_path(&path);
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let is_json = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("application/json");
    let resolved = match resolve_chat(&state, &path).await {
        Ok(Some(resolved)) => resolved,
        Ok(None) => return not_found(&state).await,
        Err(response) => return response,
    };
    let config = ChatConfig::parse(&resolved.params);
    let branding = Branding::load_or_default(&state).await;
    let heading = config.heading(&branding, &resolved.workflow_name);
    let base = base_path(&path);
    if !origin_allowed(&state, &config, &headers) {
        if is_json {
            return error_response(
                StatusCode::FORBIDDEN,
                "origin_mismatch",
                "Requests from other origins are not allowed.",
            );
        }
        return error_page(
            &state,
            StatusCode::FORBIDDEN,
            &heading,
            &heading,
            "Requests from other origins are not allowed.",
        )
        .await;
    }

    match check_access(&state, &resolved, &config, &path, &jar).await {
        AccessCheck::Allowed => {}
        AccessCheck::Denied => {
            if is_json {
                return error_response(
                    StatusCode::UNAUTHORIZED,
                    "password_required",
                    "Enter the shared password to use this chat.",
                );
            }
            return redirect_to(&base);
        }
        AccessCheck::Unavailable => {
            if is_json {
                return error_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "chat_unavailable",
                    "This chat is not available right now.",
                );
            }
            return error_page(
                &state,
                StatusCode::SERVICE_UNAVAILABLE,
                &heading,
                &heading,
                "This chat is not available right now.",
            )
            .await;
        }
    }

    let (message, honeypot) = if is_json {
        #[derive(Debug, Default, Deserialize)]
        struct ChatBody {
            #[serde(default)]
            message: String,
            #[serde(rename = "__ironpipe_hp", default)]
            honeypot: String,
        }
        match serde_json::from_slice::<ChatBody>(&body) {
            Ok(parsed) => (parsed.message, parsed.honeypot),
            Err(_) => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "malformed_request",
                    "Send a JSON object with a message field.",
                );
            }
        }
    } else {
        let mut submitted = HashMap::new();
        for (key, value) in url::form_urlencoded::parse(&body) {
            submitted.insert(key.into_owned(), value.into_owned());
        }
        (
            submitted.get("message").cloned().unwrap_or_default(),
            submitted.get(HONEYPOT_FIELD).cloned().unwrap_or_default(),
        )
    };
    let trimmed = message.trim();
    if trimmed.is_empty() {
        if is_json {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_failed",
                "Type a message first.",
            );
        }
        return error_page(
            &state,
            StatusCode::UNPROCESSABLE_ENTITY,
            &heading,
            &heading,
            "Type a message first.",
        )
        .await;
    }
    if trimmed.chars().count() > MAX_MESSAGE_CHARS {
        if is_json {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_failed",
                "Use at most 4000 characters.",
            );
        }
        return error_page(
            &state,
            StatusCode::UNPROCESSABLE_ENTITY,
            &heading,
            &heading,
            "Use at most 4000 characters.",
        )
        .await;
    }

    let rate_key = format!(
        "chat_message:{}:{}:{}",
        resolved.workflow_id,
        path,
        client.limiter_key()
    );
    if let Err(wait) = limit::check(
        &rate_key,
        CHAT_MESSAGE_LIMIT,
        CHAT_MESSAGE_WINDOW_SECS,
        state.clock().now(),
    ) {
        if is_json {
            return ApiError::rate_limited(wait.max(1)).into_response();
        }
        let message = format!("Too many messages. Try again in {} seconds.", wait.max(1));
        let mut response = error_page(
            &state,
            StatusCode::TOO_MANY_REQUESTS,
            &heading,
            &heading,
            &message,
        )
        .await;
        if let Ok(value) = HeaderValue::from_str(&wait.max(1).to_string()) {
            response.headers_mut().insert(RETRY_AFTER, value);
        }
        return response;
    }

    if !honeypot.trim().is_empty() {
        if is_json {
            return (
                StatusCode::ACCEPTED,
                axum::Json(json!({ "run_id": null, "status": "ignored" })),
            )
                .into_response();
        }
        return redirect_to(&base);
    }

    let cross_site = cross_site_embed(&state, &config);
    let (session, new_cookie) = match read_session(&jar, &resolved, &path) {
        Some(session) => (session, None),
        None => {
            let session = crate::auth::random_token();
            let cookie = session_cookie(&state, &resolved, &path, &session, cross_site);
            (session, Some(cookie))
        }
    };

    let run_id = RunId::new();
    let (turn, guard) = match begin_turn(resolved.workflow_id, &session, run_id) {
        Ok(pair) => pair,
        Err(()) => {
            if is_json {
                return error_response(
                    StatusCode::CONFLICT,
                    "busy",
                    "Wait for the reply before sending another message.",
                );
            }
            return redirect_to(&format!("{base}?error=busy"));
        }
    };
    let before_messages = match state
        .store()
        .last_messages(resolved.workflow_id, &session, DEDUPE_SNAPSHOT_LIMIT)
        .await
    {
        Ok(messages) => Some(messages),
        Err(error) => {
            tracing::error!(%error, "could not read chat history before sending");
            None
        }
    };
    let mut map = serde_json::Map::new();
    map.insert("message".to_owned(), Value::String(trimmed.to_owned()));
    map.insert("session".to_owned(), Value::String(session.clone()));
    let request = RunRequest {
        run_id,
        workflow_id: resolved.workflow_id,
        version_id: Some(resolved.version_id),
        definition: resolved.definition.clone(),
        trigger_node: resolved.node_id.clone(),
        mode: RunMode::Published,
        input: vec![Item::new(map)],
        target_node: None,
        reuse: std::collections::BTreeMap::new(),
        parent: None,
        dedupe_key: None,
    };
    let receiver = state.engine().subscribe(run_id);
    let handle = match state.engine().start(request).await {
        Ok(handle) => handle,
        Err(error) => {
            tracing::error!(%error, "could not start a chat run");
            turn.finish(TurnOutcome::Error(REPLY_FAILED.to_owned()));
            drop(guard);
            if is_json {
                return error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    "The message could not be sent. Try again later.",
                );
            }
            return error_page(
                &state,
                StatusCode::INTERNAL_SERVER_ERROR,
                &heading,
                &heading,
                "The message could not be sent. Try again later.",
            )
            .await;
        }
    };
    let task_state = state.clone();
    let task_workflow = resolved.workflow_id;
    let task_session = session.clone();
    let task_message = trimmed.to_owned();
    let task_turn = Arc::clone(&turn);
    tokio::spawn(async move {
        run_turn(
            task_state,
            handle,
            receiver,
            task_turn,
            guard,
            task_workflow,
            task_session,
            task_message,
            before_messages,
        )
        .await;
    });

    if is_json {
        let mut response = (
            StatusCode::ACCEPTED,
            axum::Json(json!({ "run_id": run_id, "status": "started" })),
        )
            .into_response();
        if let Some(cookie) = new_cookie {
            response = with_cookie(response, cookie);
        }
        return response;
    }

    let outcome = wait_for_turn(&turn).await;
    let target = match outcome {
        Some(TurnOutcome::Reply(_)) => base,
        Some(TurnOutcome::Error(_)) => format!("{base}?error=send_failed"),
        None => format!("{base}?error=timeout"),
    };
    let mut response = redirect_to(&target);
    if let Some(cookie) = new_cookie {
        response = with_cookie(response, cookie);
    }
    response
}

async fn wait_for_turn(turn: &Turn) -> Option<TurnOutcome> {
    let mut receiver = turn.notify.subscribe();
    let deadline = tokio::time::Instant::now() + FALLBACK_WAIT;
    loop {
        let (_, outcome) = turn.snapshot();
        if outcome.is_some() {
            return outcome;
        }
        tokio::select! {
            event = receiver.recv() => {
                match event {
                    Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return turn.snapshot().1,
                }
            }
            () = tokio::time::sleep_until(deadline) => return None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_turn(
    state: AppState,
    handle: RunHandle,
    mut receiver: broadcast::Receiver<RunEvent>,
    turn: Arc<Turn>,
    guard: BusyGuard,
    workflow_id: WorkflowId,
    session: String,
    user_message: String,
    before_messages: Option<Vec<ChatMessage>>,
) {
    let mut result_fut = handle.result;
    let mut receiver_open = true;
    let mut waiting = false;
    let result = loop {
        tokio::select! {
            result = &mut result_fut => {
                // Flush any streamed text queued just before the run ended.
                while let Ok(event) = receiver.try_recv() {
                    if let RunEventKind::StepText { text, .. } = event.kind {
                        turn.append(&text);
                    }
                }
                break Some(result);
            }
            event = receiver.recv(), if receiver_open => {
                match event {
                    Ok(event) => match event.kind {
                        RunEventKind::StepText { text, .. } => turn.append(&text),
                        RunEventKind::RunWaiting => {
                            waiting = true;
                            break None;
                        }
                        _ => {}
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => receiver_open = false,
                }
            }
        }
    };
    let outcome = match result {
        Some(Ok(run_result)) if run_result.status == RunStatus::Success => {
            let (streamed, _) = turn.snapshot();
            let reply = reply_text(&run_result, &streamed);
            match persist_messages(
                &state,
                workflow_id,
                &session,
                &user_message,
                &reply,
                before_messages,
            )
            .await
            {
                Ok(()) => TurnOutcome::Reply(reply),
                Err(error) => {
                    tracing::error!(%error, "could not save chat messages");
                    TurnOutcome::Error(REPLY_FAILED.to_owned())
                }
            }
        }
        Some(Ok(run_result)) => {
            tracing::debug!(
                status = run_result.status.as_str(),
                "a chat workflow ended without a reply"
            );
            TurnOutcome::Error(REPLY_FAILED.to_owned())
        }
        Some(Err(error)) => {
            tracing::error!(%error, "a chat run failed before finishing");
            TurnOutcome::Error(REPLY_FAILED.to_owned())
        }
        None if waiting => TurnOutcome::Error(
            "This workflow is waiting and cannot reply in the chat right now.".to_owned(),
        ),
        None => TurnOutcome::Error(REPLY_FAILED.to_owned()),
    };
    drop(guard);
    turn.finish(outcome);
}

fn reply_text(run_result: &ironpipe_core::RunResult, streamed: &str) -> String {
    for item in run_result.output.iter().rev() {
        if let Some(Value::String(text)) = item.json.get("text") {
            return text.clone();
        }
    }
    if !streamed.trim().is_empty() {
        return streamed.to_owned();
    }
    if run_result.output.is_empty() {
        return "The workflow finished with no reply.".to_owned();
    }
    let value = if run_result.output.len() == 1 {
        Value::Object(run_result.output[0].json.clone())
    } else {
        Value::Array(
            run_result
                .output
                .iter()
                .map(|item| Value::Object(item.json.clone()))
                .collect(),
        )
    };
    serde_json::to_string_pretty(&value)
        .unwrap_or_else(|_| "The workflow finished with no reply.".to_owned())
}

async fn persist_messages(
    state: &AppState,
    workflow_id: WorkflowId,
    session: &str,
    user_message: &str,
    reply: &str,
    before_messages: Option<Vec<ChatMessage>>,
) -> Result<(), StoreError> {
    let after_messages = state
        .store()
        .last_messages(workflow_id, session, DEDUPE_SNAPSHOT_LIMIT)
        .await?;
    if let Some(before_messages) = before_messages
        && before_messages != after_messages
    {
        // The workflow wrote to this session itself, such as AI memory with a
        // templated message. Do not append a second copy of the turn.
        return Ok(());
    }
    let now = state.clock().now();
    state
        .store()
        .append_messages(
            workflow_id,
            session,
            vec![
                ChatMessage {
                    role: ChatRole::User,
                    content: user_message.to_owned(),
                    created_at: now,
                },
                ChatMessage {
                    role: ChatRole::Assistant,
                    content: reply.to_owned(),
                    created_at: now,
                },
            ],
        )
        .await
}

async fn events(
    state: AppState,
    path: String,
    query: HashMap<String, String>,
    jar: CookieJar,
) -> Response {
    let path = normalize_path(&path);
    let resolved = match resolve_chat(&state, &path).await {
        Ok(Some(resolved)) => resolved,
        Ok(None) => return not_found(&state).await,
        Err(response) => return response,
    };
    let config = ChatConfig::parse(&resolved.params);
    match check_access(&state, &resolved, &config, &path, &jar).await {
        AccessCheck::Allowed => {}
        AccessCheck::Denied => {
            return error_response(
                StatusCode::UNAUTHORIZED,
                "password_required",
                "Enter the shared password to use this chat.",
            );
        }
        AccessCheck::Unavailable => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "chat_unavailable",
                "This chat is not available right now.",
            );
        }
    }
    let Some(session) = read_session(&jar, &resolved, &path) else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "session_required",
            "Open the chat page first.",
        );
    };
    let expected_run = query.get("run").and_then(|raw| raw.parse::<RunId>().ok());
    if query.contains_key("run") && expected_run.is_none() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "The run ID is not valid.",
        );
    }
    let Some(turn) = find_turn(resolved.workflow_id, &session, expected_run) else {
        return error_response(
            StatusCode::NOT_FOUND,
            "no_message",
            "There is no message in progress.",
        );
    };
    sse_response(turn_stream(turn))
}

fn done_payload(outcome: &TurnOutcome) -> String {
    let value = match outcome {
        TurnOutcome::Reply(text) => json!({ "text": text, "error": Value::Null }),
        TurnOutcome::Error(message) => json!({ "text": Value::Null, "error": message }),
    };
    escape_json_for_stream(&value.to_string())
}

struct StreamState {
    turn: Arc<Turn>,
    receiver: broadcast::Receiver<()>,
    heartbeat: tokio::time::Interval,
    last_sent: String,
    finished: bool,
}

fn turn_stream(turn: Arc<Turn>) -> impl Stream<Item = Result<Bytes, Infallible>> + Send + 'static {
    let now = tokio::time::Instant::now();
    let state = StreamState {
        receiver: turn.notify.subscribe(),
        turn,
        heartbeat: {
            let mut interval = tokio::time::interval_at(now + SSE_HEARTBEAT, SSE_HEARTBEAT);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval
        },
        last_sent: String::new(),
        finished: false,
    };
    stream::unfold(state, |mut state| async move {
        loop {
            if state.finished {
                return None;
            }
            let (buffer, outcome) = state.turn.snapshot();
            if buffer != state.last_sent {
                state.last_sent = buffer.clone();
                let value = json!({ "text": buffer });
                let data = escape_json_for_stream(&value.to_string());
                let frame = format!("event: chunk\ndata: {data}\n\n");
                return Some((Ok(Bytes::from(frame)), state));
            }
            if let Some(outcome) = outcome {
                state.finished = true;
                let frame = format!("event: done\ndata: {}\n\n", done_payload(&outcome));
                return Some((Ok(Bytes::from(frame)), state));
            }
            tokio::select! {
                result = state.receiver.recv() => {
                    match result {
                        Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => {
                            let (_, outcome) = state.turn.snapshot();
                            state.finished = true;
                            if let Some(outcome) = outcome {
                                let frame = format!("event: done\ndata: {}\n\n", done_payload(&outcome));
                                return Some((Ok(Bytes::from(frame)), state));
                            }
                            return None;
                        }
                    }
                }
                _ = state.heartbeat.tick() => {
                    return Some((Ok(Bytes::from_static(b": keep-alive\n\n")), state));
                }
            }
        }
    })
}

fn sse_response<S>(stream: S) -> Response
where
    S: Stream<Item = Result<Bytes, Infallible>> + Send + 'static,
{
    let mut response = Response::new(Body::from_stream(stream));
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        axum::http::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    response
}

async fn chat_script(state: AppState, path: String) -> Response {
    let path = normalize_path(&path);
    match resolve_chat(&state, &path).await {
        Ok(Some(_)) => {}
        Ok(None) => return script_not_found(),
        Err(response) => return response,
    }
    pages::layout::asset_response(
        StatusCode::OK,
        "application/javascript; charset=utf-8",
        CHAT_JS.to_owned(),
        "no-cache",
    )
}

async fn embed_script(state: AppState, path: String) -> Response {
    let path = normalize_path(&path);
    let resolved = match resolve_chat(&state, &path).await {
        Ok(Some(resolved)) => resolved,
        Ok(None) => return script_not_found(),
        Err(response) => return response,
    };
    let config = ChatConfig::parse(&resolved.params);
    let script = embed_javascript(&path, &config);
    let mut response = pages::layout::asset_response(
        StatusCode::OK,
        "application/javascript; charset=utf-8",
        script,
        "no-cache",
    );
    response
        .headers_mut()
        .insert("access-control-allow-origin", HeaderValue::from_static("*"));
    response
}

fn script_not_found() -> Response {
    pages::layout::asset_response(
        StatusCode::NOT_FOUND,
        "application/javascript; charset=utf-8",
        "/* Not found. */\n".to_owned(),
        "no-store",
    )
}

fn json_string(value: &str) -> String {
    match serde_json::to_string(value) {
        Ok(text) => text.replace("</", "<\\/"),
        Err(_) => "\"\"".to_owned(),
    }
}

fn embed_javascript(path: &str, config: &ChatConfig) -> String {
    let origins = match serde_json::to_string(&config.allowed_origins) {
        Ok(text) => text.replace("</", "<\\/"),
        Err(_) => "[]".to_owned(),
    };
    EMBED_TEMPLATE
        .replace("__ALLOWED__", &origins)
        .replace("__PATH__", &json_string(path))
}

const EMBED_TEMPLATE: &str = r##"(function () {
  "use strict";
  var script = document.currentScript;
  if (!script) { return; }
  var allowed = __ALLOWED__;
  var origin = window.location.origin;
  if (allowed.indexOf(origin) === -1) {
    if (window.console && window.console.warn) {
      window.console.warn("ironpipe chat is not allowed on this origin.");
    }
    return;
  }
  var base = new URL(script.src, window.location.href).origin;
  var path = __PATH__;
  var url = base + "/chat/" + path.split("/").map(encodeURIComponent).join("/");
  var frame = document.createElement("iframe");
  frame.src = url;
  frame.title = "Chat";
  frame.setAttribute("allow", "clipboard-write");
  frame.style.border = "0";
  frame.style.width = "100%";
  frame.style.maxWidth = "420px";
  frame.style.height = "600px";
  var target = null;
  if (script.dataset && script.dataset.target) {
    target = document.querySelector(script.dataset.target);
  }
  if (target) {
    target.appendChild(frame);
  } else if (script.parentNode) {
    script.parentNode.insertBefore(frame, script.nextSibling);
  }
})();
"##;

const CHAT_JS: &str = r##"(function () {
  "use strict";
  var root = document.getElementById("chat");
  if (!root) { return; }
  var base = root.getAttribute("data-base") || "";
  var form = document.getElementById("chat-form");
  var input = document.getElementById("chat-message");
  var sendButton = document.getElementById("chat-send");
  var newButton = document.getElementById("chat-new");
  var messages = document.getElementById("chat-messages");
  var statusLine = document.getElementById("chat-status");
  var errorBox = document.getElementById("chat-error");
  var honeypot = document.getElementById("hp-honeypot");
  var busy = false;
  var currentSource = null;

  function setStatus(text) {
    if (statusLine) { statusLine.textContent = text; }
  }
  function showConnectionError(text) {
    if (!errorBox) { return; }
    errorBox.textContent = "";
    var paragraph = document.createElement("p");
    paragraph.textContent = text;
    errorBox.appendChild(paragraph);
    errorBox.hidden = false;
  }
  function clearConnectionError() {
    if (!errorBox) { return; }
    errorBox.hidden = true;
    errorBox.textContent = "";
  }
  function scrollToEnd() {
    if (messages) { messages.scrollTop = messages.scrollHeight; }
  }
  function setBusy(value) {
    busy = value;
    if (sendButton) { sendButton.disabled = value; }
    if (newButton) { newButton.disabled = value; }
    root.setAttribute("aria-busy", value ? "true" : "false");
  }
  function makeBubble(role) {
    var item = document.createElement("div");
    item.className = "bubble " + role;
    var content = document.createElement("div");
    content.className = "bubble-content";
    item.appendChild(content);
    if (messages) { messages.appendChild(item); scrollToEnd(); }
    return { item: item, content: content };
  }
  function showTyping(bubble) {
    bubble.content.textContent = "";
    var dots = document.createElement("span");
    dots.className = "typing-dots";
    dots.setAttribute("aria-hidden", "true");
    dots.textContent = "\u2022\u2022\u2022";
    var label = document.createElement("span");
    label.className = "sr-only";
    label.textContent = "Assistant is typing\u2026";
    bubble.content.appendChild(dots);
    bubble.content.appendChild(label);
    scrollToEnd();
  }
  function showFailure(bubble, text, retryText) {
    bubble.content.textContent = "";
    var paragraph = document.createElement("p");
    paragraph.className = "bubble-error";
    paragraph.textContent = text;
    bubble.content.appendChild(paragraph);
    var retry = document.createElement("button");
    retry.type = "button";
    retry.className = "secondary";
    retry.textContent = "Retry";
    retry.setAttribute("aria-label", "Retry sending your message");
    retry.addEventListener("click", function () {
      retry.disabled = true;
      sendMessage(retryText, bubble);
    });
    bubble.content.appendChild(retry);
    scrollToEnd();
  }
  function parseJson(text) {
    try { return JSON.parse(text); } catch (error) { return null; }
  }
  function streamReply(bubble, runId, retryText) {
    if (currentSource) { currentSource.close(); currentSource = null; }
    var source = new EventSource(base + "/events?run=" + encodeURIComponent(runId));
    currentSource = source;
    var finished = false;
    var started = false;
    source.addEventListener("chunk", function (event) {
      var data = parseJson(event.data);
      if (!data || typeof data.text !== "string") { return; }
      if (!started) {
        started = true;
        bubble.content.textContent = "";
      }
      bubble.content.textContent = data.text;
      scrollToEnd();
    });
    source.addEventListener("done", function (event) {
      finished = true;
      source.close();
      if (currentSource === source) { currentSource = null; }
      var data = parseJson(event.data) || {};
      setBusy(false);
      if (data.error) {
        setStatus("The reply failed.");
        showFailure(bubble, typeof data.error === "string" ? data.error : "The reply failed. Try again.", retryText);
        return;
      }
      var text = typeof data.text === "string" ? data.text : bubble.content.textContent;
      bubble.content.textContent = text;
      scrollToEnd();
      setStatus("Reply received.");
    });
    source.onerror = function () {
      if (finished) { return; }
      finished = true;
      source.close();
      if (currentSource === source) { currentSource = null; }
      setBusy(false);
      setStatus("The connection was interrupted.");
      showFailure(bubble, "The connection was interrupted. Try again.", retryText);
    };
  }
  function sendMessage(text, existingBubble) {
    if (busy) { return; }
    clearConnectionError();
    setBusy(true);
    setStatus("Sending your message.");
    if (input) { input.value = ""; }
    var bubble;
    if (existingBubble) {
      bubble = existingBubble;
      showTyping(bubble);
    } else {
      makeBubble("user").content.textContent = text;
      bubble = makeBubble("assistant");
      showTyping(bubble);
    }
    var body = JSON.stringify({ message: text, "__ironpipe_hp": honeypot ? honeypot.value : "" });
    fetch(base + "/message", {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/json", "Accept": "application/json" },
      body: body
    }).then(function (response) {
      return response.json().catch(function () { return null; }).then(function (data) {
        return { ok: response.ok, data: data };
      });
    }).then(function (result) {
      if (!result.ok || !result.data || !result.data.run_id) {
        var message = "The message could not be sent. Try again.";
        if (result.data && result.data.error && typeof result.data.error.message === "string") {
          message = result.data.error.message;
        }
        setBusy(false);
        setStatus("The message could not be sent.");
        showFailure(bubble, message, text);
        return;
      }
      setStatus("Assistant is typing.");
      streamReply(bubble, result.data.run_id, text);
    }).catch(function () {
      setBusy(false);
      setStatus("The message could not be sent.");
      showFailure(bubble, "The message could not be sent. Check your connection and try again.", text);
    });
  }
  if (form) {
    form.addEventListener("submit", function (event) {
      event.preventDefault();
      if (busy || !input) { return; }
      var text = input.value.trim();
      if (!text) {
        showConnectionError("Type a message first.");
        input.focus();
        return;
      }
      sendMessage(text, null);
    });
  }
  if (newButton) {
    newButton.addEventListener("click", function () {
      if (busy) { return; }
      if (currentSource) { currentSource.close(); currentSource = null; }
      newButton.disabled = true;
      fetch(base + "/new", { method: "POST", credentials: "same-origin" })
        .then(function (response) {
          if (response.ok) {
            window.location.reload();
            return;
          }
          newButton.disabled = false;
          showConnectionError("Could not start a new conversation. Try again.");
        })
        .catch(function () {
          newButton.disabled = false;
          showConnectionError("Could not start a new conversation. Try again.");
        });
    });
  }
})();
"##;
