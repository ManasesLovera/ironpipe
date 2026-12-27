//! Public agent chat routes: page, streaming message endpoint, shared password,
//! page script, and embeddable widget script.

use std::collections::HashMap;
use std::convert::Infallible;
use std::time::Duration;

use axum::{
    Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{ORIGIN, RETRY_AFTER, SET_COOKIE},
    },
    response::{IntoResponse, Redirect, Response, sse::Event},
    routing::{get, post},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use futures_util::stream;
use hmac::{Hmac, KeyInit, Mac};
use ironpipe_ai::agent::{TurnEvent, TurnRequest};
use ironpipe_core::{
    Agent, AgentChannelKind, AgentMessage, AgentSession, AgentSessionId, CancellationToken,
    CredentialResolver, MessageView, store::StoreError,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::time::Instant;
use zeroize::Zeroizing;

use crate::{
    agents::{Turn, TurnItem},
    error::ApiError,
    middleware::{ClientIp, same_origin},
    pages::{
        agent_chat::{self as page, ChatPage},
        chat::{self, ChatAccess, ChatConfig},
        error_page,
        html::escape_json_for_stream,
        layout::{Branding, asset_response, csp_plain, csp_scripted, html_response, render_page},
        limit, not_found,
    },
    state::AppState,
};

/// Largest accepted request body.
const BODY_LIMIT: usize = 16 * 1024;
/// Longest chat message in characters.
const MAX_MESSAGE_CHARS: usize = 4_000;
/// Messages accepted per visitor, agent, and window.
const MESSAGE_LIMIT: usize = 20;
/// Password attempts allowed per visitor, agent, and window.
const UNLOCK_LIMIT: usize = 5;
/// Window of both rate limits in seconds.
const WINDOW_SECS: i64 = 60;
/// Longest time for one reply, including its stream.
const REPLY_TIMEOUT: Duration = Duration::from_secs(65);
/// Newest stored messages shown on page load.
const HISTORY_LIMIT: u32 = 200;
/// Lifetime of the visitor and unlock cookies.
const COOKIE_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Channel name of web chat sessions.
const CHANNEL: &str = "web";
/// Setting holding the key that signs visitor cookies. No API returns it.
const COOKIE_KEY_SETTING: &str = "agent_chat.cookie_key";
const ACCESS_LABEL: &str = "ironpipe.agent.access.v1";
const VISITOR_LABEL: &str = "ironpipe.agent.visitor.v1";
const UNAVAILABLE: &str = "This chat is not available right now.";
const NOT_SET_UP: &str =
    "This chat is not set up yet. The owner needs to choose a model for the agent.";
const BAD_ORIGIN: &str = "Requests from other origins are not allowed.";

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/agent/{slug}", get(show))
        .route("/agent/{slug}/message", post(message))
        .route("/agent/{slug}/unlock", post(unlock))
        .route("/agent/{slug}/chat.js", get(chat_script))
        .route("/agent/{slug}/widget.js", get(widget_script))
}

/// An agent whose web channel is on.
struct WebChat {
    agent: Agent,
    config: ChatConfig,
    title: String,
}

impl WebChat {
    fn base(&self) -> String {
        format!("/agent/{}", self.agent.slug)
    }

    fn has_model(&self) -> bool {
        self.agent.model.primary.is_some()
    }

    fn allows_framing(&self) -> bool {
        !self.config.allowed_origins.is_empty()
    }

    /// Whether the request comes from this server, an allowed origin, or a
    /// client that sends no `Origin`.
    fn allows_request(&self, state: &AppState, headers: &HeaderMap) -> bool {
        headers.get(ORIGIN).is_none_or(|value| {
            value.to_str().is_ok_and(|origin| {
                same_origin(&state.config().public_url, origin) || self.config.allows_origin(origin)
            })
        })
    }

    fn cookie_name(&self, kind: char) -> String {
        format!("ironpipe_agent_{kind}_{}", self.agent.id)
    }

    fn cookie(&self, state: &AppState, kind: char, value: String) -> Cookie<'static> {
        let secure = state.config().cookie_secure();
        // Browsers only send cookies to a cross-site frame with `None; Secure`.
        let same_site = if secure && self.allows_framing() {
            SameSite::None
        } else {
            SameSite::Lax
        };
        let mut cookie = Cookie::build((self.cookie_name(kind), value))
            .path(self.base())
            .http_only(true)
            .same_site(same_site)
            .secure(secure)
            .build();
        if let Ok(age) = COOKIE_AGE.try_into() {
            cookie.set_max_age(Some(age));
        }
        cookie
    }
}

/// Finds the chat of a slug, or `None` when there is no agent or its web channel is off.
async fn find(state: &AppState, slug: &str) -> Result<Option<WebChat>, StoreError> {
    let Some(agent) = state.store().find_agent_by_slug(slug).await? else {
        return Ok(None);
    };
    let Some(channel) = agent
        .channels
        .iter()
        .find(|channel| channel.kind == AgentChannelKind::Web && channel.enabled)
    else {
        return Ok(None);
    };
    let title = channel
        .config
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or(&agent.name)
        .to_owned();
    let config = ChatConfig::parse(&Value::Object(channel.config.clone()));
    Ok(Some(WebChat {
        agent,
        config,
        title,
    }))
}

async fn failure(state: &AppState, error: &StoreError) -> Response {
    tracing::error!(%error, "could not read an agent chat");
    error_page(
        state,
        StatusCode::INTERNAL_SERVER_ERROR,
        "Chat unavailable",
        "Chat unavailable",
        "The chat could not be loaded. Try again later.",
    )
    .await
}

enum Access {
    Allowed,
    Denied,
    Unavailable,
}

async fn password(state: &AppState, credential_id: &str) -> Option<Zeroizing<String>> {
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
            tracing::warn!("could not load the agent chat password credential");
            None
        }
    }
}

/// HMAC-SHA256 of the parts. Only the last part may contain `:`.
fn mac(key: &str, parts: &[&str]) -> Option<Hmac<Sha256>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).ok()?;
    mac.update(parts.join(":").as_bytes());
    Some(mac)
}

fn sign(key: &str, parts: &[&str]) -> Option<String> {
    Some(hex::encode(mac(key, parts)?.finalize().into_bytes()))
}

/// Checks a signature in constant time.
fn verify(key: &str, parts: &[&str], signature: &str) -> bool {
    let (Some(mac), Ok(signature)) = (mac(key, parts), hex::decode(signature)) else {
        return false;
    };
    mac.verify_slice(&signature).is_ok()
}

async fn check_access(state: &AppState, web: &WebChat, jar: &CookieJar) -> Access {
    let ChatAccess::Password { credential_id } = &web.config.access else {
        return Access::Allowed;
    };
    let Some(secret) = password(state, credential_id).await else {
        return Access::Unavailable;
    };
    let agent = web.agent.id.to_string();
    match jar.get(&web.cookie_name('a')) {
        Some(cookie) if verify(&secret, &[ACCESS_LABEL, &agent], cookie.value()) => Access::Allowed,
        _ => Access::Denied,
    }
}

/// The key that signs visitor cookies, created on first use and kept across restarts.
async fn cookie_key(state: &AppState) -> Result<Zeroizing<String>, StoreError> {
    static CREATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let read = async || {
        Ok::<_, StoreError>(
            state
                .store()
                .get_setting(COOKIE_KEY_SETTING)
                .await?
                .and_then(|value| value.as_str().map(|key| Zeroizing::new(key.to_owned()))),
        )
    };
    if let Some(key) = read().await? {
        return Ok(key);
    }
    let _guard = CREATE.lock().await;
    if let Some(key) = read().await? {
        return Ok(key);
    }
    let key = Zeroizing::new(crate::auth::random_token());
    state
        .store()
        .set_settings([(COOKIE_KEY_SETTING.to_owned(), json!(key.as_str()))].into())
        .await?;
    Ok(key)
}

/// The visitor named by a correctly signed cookie.
async fn visitor(
    state: &AppState,
    web: &WebChat,
    jar: &CookieJar,
) -> Result<Option<String>, StoreError> {
    let name = web.cookie_name('v');
    let Some((visitor, signature)) = jar
        .get(&name)
        .and_then(|cookie| cookie.value().split_once('.'))
    else {
        return Ok(None);
    };
    let key = cookie_key(state).await?;
    let agent = web.agent.id.to_string();
    let valid = verify(&key, &[VISITOR_LABEL, &agent, visitor], signature);
    Ok(valid.then(|| visitor.to_owned()))
}

async fn history(
    state: &AppState,
    web: &WebChat,
    jar: &CookieJar,
) -> Result<Vec<AgentMessage>, StoreError> {
    // Only returning visitors have a session, so first page views store nothing.
    let Some(visitor) = visitor(state, web, jar).await? else {
        return Ok(Vec::new());
    };
    let now = state.clock().now();
    let session = state
        .store()
        .find_or_create_agent_session(AgentSession {
            id: AgentSessionId::new(),
            agent_id: web.agent.id,
            channel: CHANNEL.to_owned(),
            session_key: format!("{CHANNEL}:{visitor}"),
            title: String::new(),
            external_user: None,
            created_at: now,
            updated_at: now,
        })
        .await?;
    state
        .store()
        .list_agent_messages(web.agent.id, session.id, Some(HISTORY_LIMIT))
        .await
}

fn unlock_page(
    branding: &Branding,
    web: &WebChat,
    status: StatusCode,
    embed: bool,
    error: Option<&str>,
) -> Response {
    let query = if embed { "?embed=1" } else { "" };
    let action = format!("{}/unlock{query}", web.base());
    let body = chat::render_unlock(&web.title, &action, error);
    html_response(
        status,
        render_page(branding, &web.title, &body, &[]),
        &csp_plain(&web.config.frame_ancestors()),
        web.allows_framing(),
    )
}

fn is_embed(query: &HashMap<String, String>) -> bool {
    query.get("embed").is_some_and(|value| value == "1")
}

async fn show(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    jar: CookieJar,
) -> Response {
    let web = match find(&state, &slug).await {
        Ok(Some(web)) => web,
        Ok(None) => return not_found(&state).await,
        Err(error) => return failure(&state, &error).await,
    };
    let unavailable = |message| {
        error_page(
            &state,
            StatusCode::SERVICE_UNAVAILABLE,
            &web.title,
            &web.title,
            message,
        )
    };
    if !web.has_model() {
        return unavailable(NOT_SET_UP).await;
    }
    let embed = is_embed(&query);
    let branding = Branding::load_or_default(&state).await;
    match check_access(&state, &web, &jar).await {
        Access::Allowed => {}
        Access::Denied => return unlock_page(&branding, &web, StatusCode::OK, embed, None),
        Access::Unavailable => return unavailable(UNAVAILABLE).await,
    }
    let history = match history(&state, &web, &jar).await {
        Ok(history) => history,
        Err(error) => return failure(&state, &error).await,
    };
    let html = page::render(
        &branding,
        &ChatPage {
            heading: &web.title,
            base: &web.base(),
            welcome: &web.config.welcome_message,
            history: &history,
            embed,
        },
    );
    html_response(
        StatusCode::OK,
        html,
        &csp_scripted(&web.config.frame_ancestors()),
        web.allows_framing(),
    )
}

async fn unlock(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    client: ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    body: Bytes,
) -> Response {
    if body.len() > BODY_LIMIT {
        return ApiError::body_too_large().into_response();
    }
    let web = match find(&state, &slug).await {
        Ok(Some(web)) if web.has_model() => web,
        Ok(_) => return not_found(&state).await,
        Err(error) => return failure(&state, &error).await,
    };
    let refuse = |status, message| error_page(&state, status, &web.title, &web.title, message);
    if !web.allows_request(&state, &headers) {
        return refuse(StatusCode::FORBIDDEN, BAD_ORIGIN).await;
    }
    let embed = is_embed(&query);
    let target = if embed {
        format!("{}?embed=1", web.base())
    } else {
        web.base()
    };
    let ChatAccess::Password { credential_id } = &web.config.access else {
        return Redirect::to(&target).into_response();
    };
    let Some(secret) = password(&state, credential_id).await else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE).await;
    };
    let branding = Branding::load_or_default(&state).await;
    let rate_key = format!("agent_unlock:{}:{}", web.agent.id, client.limiter_key());
    if let Err(wait) = limit::check(&rate_key, UNLOCK_LIMIT, WINDOW_SECS, state.clock().now()) {
        let message = format!("Too many attempts. Try again in {wait} seconds.");
        let status = StatusCode::TOO_MANY_REQUESTS;
        let mut response = unlock_page(&branding, &web, status, embed, Some(&message));
        response.headers_mut().insert(RETRY_AFTER, wait.into());
        return response;
    }
    let candidate = url::form_urlencoded::parse(&body)
        .find(|(key, _)| key == "password")
        .map(|(_, value)| Zeroizing::new(value.into_owned()))
        .unwrap_or_default();
    let agent = web.agent.id.to_string();
    let parts = [ACCESS_LABEL, agent.as_str()];
    // The token of a password is its signature, so comparing tokens compares
    // passwords in constant time.
    let token = sign(&candidate, &parts).filter(|token| verify(&secret, &parts, token));
    let Some(token) = token else {
        return unlock_page(
            &branding,
            &web,
            StatusCode::UNAUTHORIZED,
            embed,
            Some("That password is not correct. Try again."),
        );
    };
    limit::clear(&rate_key);
    let jar = jar.add(web.cookie(&state, 'a', token));
    (jar, Redirect::to(&target)).into_response()
}

fn error_response(status: StatusCode, code: &str, message: &str) -> Response {
    ApiError::new(status, code, message).into_response()
}

fn internal(error: &StoreError) -> Response {
    ApiError::internal(error).into_response()
}

#[derive(Deserialize)]
struct MessageBody {
    message: String,
}

async fn message(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    client: ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    body: Bytes,
) -> Response {
    let deadline = Instant::now() + REPLY_TIMEOUT;
    if body.len() > BODY_LIMIT {
        return ApiError::body_too_large().into_response();
    }
    let web = match find(&state, &slug).await {
        Ok(Some(web)) => web,
        Ok(None) => {
            return error_response(
                StatusCode::NOT_FOUND,
                "not_found",
                "This chat does not exist.",
            );
        }
        Err(error) => return internal(&error),
    };
    if !web.has_model() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "chat_unavailable",
            NOT_SET_UP,
        );
    }
    if !web.allows_request(&state, &headers) {
        return error_response(StatusCode::FORBIDDEN, "origin_mismatch", BAD_ORIGIN);
    }
    match check_access(&state, &web, &jar).await {
        Access::Allowed => {}
        Access::Denied => {
            return error_response(
                StatusCode::UNAUTHORIZED,
                "password_required",
                "Enter the shared password to use this chat.",
            );
        }
        Access::Unavailable => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "chat_unavailable",
                UNAVAILABLE,
            );
        }
    }
    let Ok(MessageBody { message }) = serde_json::from_slice(&body) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "malformed_request",
            "Send a JSON object with a message field.",
        );
    };
    let input = message.trim();
    if input.is_empty() || input.chars().count() > MAX_MESSAGE_CHARS {
        return ApiError::field("message", "Use 1 to 4000 characters.").into_response();
    }
    // Keyed by address: a limit keyed by cookie could be avoided by dropping it.
    let rate_key = format!("agent_message:{}:{}", web.agent.id, client.limiter_key());
    if let Err(wait) = limit::check(&rate_key, MESSAGE_LIMIT, WINDOW_SECS, state.clock().now()) {
        return ApiError::rate_limited(wait).into_response();
    }
    let (visitor, cookie) = match visitor(&state, &web, &jar).await {
        Ok(Some(visitor)) => (visitor, None),
        Ok(None) => {
            let key = match cookie_key(&state).await {
                Ok(key) => key,
                Err(error) => return internal(&error),
            };
            let visitor = crate::auth::random_token();
            let agent = web.agent.id.to_string();
            let Some(signature) = sign(&key, &[VISITOR_LABEL, &agent, &visitor]) else {
                return ApiError::internal("could not sign a visitor cookie").into_response();
            };
            let cookie = web.cookie(&state, 'v', format!("{visitor}.{signature}"));
            (visitor, Some(cookie))
        }
        Err(error) => return internal(&error),
    };

    let request = TurnRequest {
        session_key: format!("{CHANNEL}:{visitor}"),
        input: input.to_owned(),
        agent: web.agent,
        channel: CHANNEL.to_owned(),
        external_user: None,
        history: None,
        extra_instructions: None,
        // Replaced by the turn.
        cancel: CancellationToken::new(),
    };
    let turn = Turn::start(
        state.agents().runtime().clone(),
        request,
        &state.shutdown_signal(),
    );
    let mut response = super::agents::event_stream(events(turn, deadline));
    if let Some(cookie) = cookie
        && let Ok(value) = HeaderValue::from_str(&cookie.to_string())
    {
        response.headers_mut().append(SET_COOKIE, value);
    }
    response
}

/// The events of a turn. Dropping the stream, as on a disconnect or at the
/// deadline, cancels the turn.
fn events(
    turn: Turn,
    deadline: Instant,
) -> impl futures_util::Stream<Item = Result<Event, Infallible>> {
    stream::unfold(Some(turn), move |turn| async move {
        let mut turn = turn?;
        let (data, rest) = match tokio::time::timeout_at(deadline, turn.next()).await {
            Ok(None) => return None,
            Ok(Some(TurnItem::Event(event))) => (event_json(event), Some(turn)),
            Ok(Some(TurnItem::End(result))) => {
                let data = match *result {
                    Ok(outcome) => json!({
                        "type": "done",
                        "message": MessageView::from(outcome.message),
                        "model": outcome.model,
                        "usage": {
                            "tokens_in": outcome.usage.tokens_in,
                            "tokens_out": outcome.usage.tokens_out,
                        },
                    }),
                    Err(error) => json!({ "type": "error", "message": error.message }),
                };
                (data, None)
            }
            Err(_) => (
                json!({ "type": "error", "message": "The reply took too long. Try again." }),
                None,
            ),
        };
        let event = Event::default().data(escape_json_for_stream(&data.to_string()));
        Some((Ok(event), rest))
    })
}

fn event_json(event: TurnEvent) -> Value {
    match event {
        TurnEvent::Text(text) => json!({ "type": "text", "text": text }),
        TurnEvent::ToolStart { name } => json!({ "type": "tool_start", "name": name }),
        TurnEvent::ToolEnd { name, ok } => json!({ "type": "tool_end", "name": name, "ok": ok }),
        TurnEvent::Error { message } => json!({ "type": "error", "message": message }),
    }
}

fn script(status: StatusCode, body: String) -> Response {
    asset_response(
        status,
        "application/javascript; charset=utf-8",
        body,
        "no-cache",
    )
}

/// The chat of a slug if it can serve scripts, or the response to send instead.
async fn scripted(state: &AppState, slug: &str) -> Result<WebChat, Response> {
    match find(state, slug).await {
        Ok(Some(web)) if web.has_model() => Ok(web),
        Ok(_) => Err(script(
            StatusCode::NOT_FOUND,
            "/* Not found. */\n".to_owned(),
        )),
        Err(error) => Err(internal(&error)),
    }
}

async fn chat_script(State(state): State<AppState>, Path(slug): Path<String>) -> Response {
    match scripted(&state, &slug).await {
        Ok(_) => script(StatusCode::OK, page::CHAT_JS.to_owned()),
        Err(response) => response,
    }
}

async fn widget_script(State(state): State<AppState>, Path(slug): Path<String>) -> Response {
    let web = match scripted(&state, &slug).await {
        Ok(web) => web,
        Err(response) => return response,
    };
    let branding = Branding::load_or_default(&state).await;
    let body = page::widget_javascript(
        &web.agent.slug,
        &web.title,
        &web.config.allowed_origins,
        &branding,
    );
    let mut response = script(StatusCode::OK, body);
    response
        .headers_mut()
        .insert("access-control-allow-origin", HeaderValue::from_static("*"));
    response
}
