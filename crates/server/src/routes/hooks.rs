//! Routes of the `hooks` API area: published webhooks, test hooks, and test
//! listening.
//!
//! A published webhook finds an active trigger of a published version by path
//! and method, checks authentication, parses the request, and starts a run.
//! Test listening waits for one event for a draft trigger on `/hook-test/{path}`.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Mutex, OnceLock, PoisonError},
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Path, RawQuery, State, rejection::BytesRejection},
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, StatusCode,
        header::{CONTENT_TYPE, LOCATION, ORIGIN, VARY},
    },
    response::{IntoResponse, Response},
    routing::{any, post},
};
use base64::Engine as _;
use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit as _, Mac};
use ironpipe_core::{
    Credential, CredentialResolver, EngineError, Item, ResponseBody, RunHandle, RunId, RunLauncher,
    RunMode, RunRequest, RunResult, RunStatus, TriggerResponse, VersionId, Workflow, WorkflowId,
    store::{TriggerFilter, TriggerKind},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq as _;
use tower_http::timeout::TimeoutLayer;

use crate::{
    error::{ApiError, ApiJson},
    middleware::ClientIp,
    services::listen,
    state::AppState,
};

/// Longest time a webhook request waits for the run's response.
const WAIT_LIMIT_SECONDS: i64 = 30;
/// Requests allowed to one webhook path from one client in a window.
const RATE_LIMIT_MAX: usize = 60;
/// Length of the per-path rate-limit window in seconds.
const RATE_LIMIT_WINDOW_SECS: i64 = 60;
/// Most distinct rate-limit buckets kept before old ones are dropped.
const MAX_RATE_BUCKETS: usize = 4_096;
/// HTTP timeout for public webhook requests and test listeners.
const HOOK_HTTP_TIMEOUT: Duration = Duration::from_secs(65);

static RATE_LIMITS: OnceLock<Mutex<HashMap<String, VecDeque<DateTime<Utc>>>>> = OnceLock::new();

/// Builds the public webhook routes and the authenticated listen API.
pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/hook/{*path}", any(published_hook))
        .route("/hook-test/{*path}", any(test_hook))
        .route(
            "/api/workflows/{id}/listen",
            post(start_listen).delete(stop_listen),
        )
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            HOOK_HTTP_TIMEOUT,
        ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthKind {
    None,
    Basic,
    Header,
    Hmac,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponseMode {
    Immediate,
    LastStep,
    RespondStep,
}

/// The settings of one webhook trigger step.
#[derive(Debug, Clone)]
struct TriggerConfig {
    method: Option<String>,
    authentication: AuthKind,
    basic_credential: Option<String>,
    header_credential: Option<String>,
    hmac_credential: Option<String>,
    response_mode: ResponseMode,
    cors_origins: Vec<String>,
}

impl TriggerConfig {
    fn from_params(params: &Value) -> Result<Self, &'static str> {
        let raw_method = params
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("POST")
            .trim();
        let method = if raw_method.is_empty() || raw_method.eq_ignore_ascii_case("ANY") {
            None
        } else {
            Some(raw_method.to_ascii_uppercase())
        };

        let authentication = match params
            .get("authentication")
            .and_then(Value::as_str)
            .unwrap_or("none")
            .trim()
        {
            "" | "none" => AuthKind::None,
            "basic" => AuthKind::Basic,
            "header" => AuthKind::Header,
            "hmac" => AuthKind::Hmac,
            _ => return Err("The webhook trigger has an unknown authentication type."),
        };

        let response_mode = match params
            .get("response_mode")
            .and_then(Value::as_str)
            .unwrap_or("immediate")
            .trim()
        {
            "" | "immediate" => ResponseMode::Immediate,
            "last_step" => ResponseMode::LastStep,
            "respond_step" => ResponseMode::RespondStep,
            _ => return Err("The webhook trigger has an unknown response mode."),
        };

        let credential = |key: &str| {
            params
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        };

        let cors_origins = params
            .get("cors_origins")
            .and_then(Value::as_str)
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|origin| !origin.is_empty())
            .map(str::to_owned)
            .collect();

        Ok(Self {
            method,
            authentication,
            basic_credential: credential("auth_credential"),
            header_credential: credential("header_credential"),
            hmac_credential: credential("hmac_credential"),
            response_mode,
            cors_origins,
        })
    }

    fn allowed_origin(&self, headers: &HeaderMap) -> Option<String> {
        let origin = headers.get(ORIGIN)?.to_str().ok()?.trim();
        if self.cors_origins.is_empty() {
            return None;
        }
        if self.cors_origins.iter().any(|allowed| allowed == "*") {
            return Some("*".to_owned());
        }
        if self.cors_origins.iter().any(|allowed| allowed == origin) {
            Some(origin.to_owned())
        } else {
            None
        }
    }
}

struct ResolvedHook {
    config: TriggerConfig,
    path: String,
    workflow_id: WorkflowId,
    version_id: Option<VersionId>,
    definition: Workflow,
    trigger_node: String,
    listener: Option<listen::Listener>,
}

struct HookEvent {
    method: Method,
    headers: HeaderMap,
    query: Option<String>,
    client: ClientIp,
    body: Result<Bytes, BytesRejection>,
}

fn trigger_path(params: &Value) -> Option<String> {
    params
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

fn validate_trigger_path(path: &str) -> Result<(), &'static str> {
    if path.starts_with('/') || path.ends_with('/') {
        return Err("Remove the leading or trailing slash from the path.");
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err("Use non-empty path segments without \".\" or \"..\".");
        }
        if !segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
        {
            return Err(
                "Use only letters, digits, hyphens, underscores, dots, tildes, and slashes.",
            );
        }
    }
    Ok(())
}

fn parse_workflow_id(raw: &str) -> Result<WorkflowId, ApiError> {
    raw.parse().map_err(|_| ApiError::not_found("workflow"))
}

#[derive(Debug, Deserialize)]
struct ListenRequest {
    #[serde(default)]
    trigger_node: Option<String>,
}

#[derive(Debug, Serialize)]
struct ListeningView {
    url: String,
    expires_at: DateTime<Utc>,
}

async fn start_listen(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    ApiJson(request): ApiJson<ListenRequest>,
) -> Result<Json<ListeningView>, ApiError> {
    let id = parse_workflow_id(&raw_id)?;
    let record = state
        .store()
        .get_workflow(id)
        .await?
        .filter(|record| !record.archived)
        .ok_or_else(|| ApiError::not_found("workflow"))?;

    let requested = request
        .trigger_node
        .as_deref()
        .map(str::trim)
        .filter(|node_id| !node_id.is_empty());
    let node = match requested {
        Some(node_id) => record
            .draft
            .node(node_id)
            .filter(|node| node.node_type == "trigger.webhook"),
        None => record
            .draft
            .nodes
            .iter()
            .find(|node| node.node_type == "trigger.webhook"),
    }
    .ok_or_else(|| ApiError::field("trigger_node", "Choose a webhook trigger to listen for."))?;

    let node_id = node.id.clone();
    let path = trigger_path(&node.params)
        .ok_or_else(|| ApiError::field("path", "Add a path to the webhook trigger."))?;
    validate_trigger_path(&path).map_err(|message| ApiError::field("path", message))?;

    let expires_at = listen::register(&state, id, &node_id, &path);
    let base = state.config().public_url.as_str().trim_end_matches('/');
    let url = format!("{base}/hook-test/{path}");
    Ok(Json(ListeningView { url, expires_at }))
}

async fn stop_listen(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse_workflow_id(&raw_id)?;
    if state.store().get_workflow(id).await?.is_none() {
        return Err(ApiError::not_found("workflow"));
    }
    listen::cancel(&state, id);
    Ok(StatusCode::NO_CONTENT)
}

async fn published_hook(
    State(state): State<AppState>,
    Path(path): Path<String>,
    method: Method,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
    client: ClientIp,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let resolved = match resolve_published(&state, &path, &method, &headers).await {
        Ok(resolved) => resolved,
        Err(error) => return error.into_response(),
    };
    let cors = resolved.config.allowed_origin(&headers);
    let event = HookEvent {
        method,
        headers,
        query,
        client,
        body,
    };
    let response = match handle_event(&state, &resolved, event, cors.as_deref()).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    };
    apply_cors(response, cors.as_deref())
}

async fn test_hook(
    State(state): State<AppState>,
    Path(path): Path<String>,
    method: Method,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
    client: ClientIp,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Some(listener) = listen::peek(&state, &path) else {
        return ApiError::not_found("webhook").into_response();
    };
    let resolved = match resolve_test(&state, &listener, &path, &method, &headers).await {
        Ok(resolved) => resolved,
        Err(error) => return error.into_response(),
    };
    let cors = resolved.config.allowed_origin(&headers);
    let event = HookEvent {
        method,
        headers,
        query,
        client,
        body,
    };
    let response = match handle_event(&state, &resolved, event, cors.as_deref()).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    };
    apply_cors(response, cors.as_deref())
}

async fn resolve_published(
    state: &AppState,
    path: &str,
    method: &Method,
    headers: &HeaderMap,
) -> Result<ResolvedHook, ApiError> {
    let candidates = state
        .store()
        .find_active_triggers(&TriggerFilter {
            kind: Some(TriggerKind::Webhook),
            method: None,
            path: Some(path.to_owned()),
            workflow_id: None,
        })
        .await?;
    if candidates.is_empty() {
        return Err(ApiError::not_found("webhook"));
    }

    let requested_method = headers
        .get("access-control-request-method")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim().to_ascii_uppercase());
    let preflight =
        *method == Method::OPTIONS && headers.contains_key(ORIGIN) && requested_method.is_some();

    let chosen = if preflight {
        let wanted = requested_method.as_deref().unwrap_or_default();
        candidates
            .iter()
            .find(|candidate| {
                candidate
                    .trigger
                    .method
                    .as_deref()
                    .is_some_and(|candidate_method| candidate_method.eq_ignore_ascii_case(wanted))
            })
            .or_else(|| {
                candidates
                    .iter()
                    .find(|candidate| candidate.trigger.method.is_none())
            })
            .or_else(|| candidates.first())
    } else {
        let requested = method.as_str().to_ascii_uppercase();
        candidates
            .iter()
            .find(|candidate| {
                candidate
                    .trigger
                    .method
                    .as_deref()
                    .is_some_and(|candidate_method| {
                        candidate_method.eq_ignore_ascii_case(&requested)
                    })
            })
            .or_else(|| {
                candidates
                    .iter()
                    .find(|candidate| candidate.trigger.method.is_none())
            })
    };

    let Some(candidate) = chosen else {
        return Err(ApiError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            "This method is not allowed for this address.",
        ));
    };

    let version = state
        .store()
        .get_version(candidate.version_id)
        .await?
        .ok_or_else(|| ApiError::not_found("webhook"))?;
    let node = version
        .definition
        .node(&candidate.trigger.node_id)
        .filter(|node| node.node_type == "trigger.webhook")
        .ok_or_else(|| ApiError::not_found("webhook"))?;
    let config = TriggerConfig::from_params(&node.params).map_err(ApiError::internal)?;

    Ok(ResolvedHook {
        config,
        path: path.to_owned(),
        workflow_id: candidate.workflow_id,
        version_id: Some(candidate.version_id),
        definition: version.definition,
        trigger_node: candidate.trigger.node_id.clone(),
        listener: None,
    })
}

async fn resolve_test(
    state: &AppState,
    listener: &listen::Listener,
    path: &str,
    method: &Method,
    headers: &HeaderMap,
) -> Result<ResolvedHook, ApiError> {
    let record = state
        .store()
        .get_workflow(listener.workflow_id)
        .await?
        .filter(|record| !record.archived)
        .ok_or_else(|| ApiError::not_found("webhook"))?;
    let node = record
        .draft
        .node(&listener.trigger_node)
        .filter(|node| node.node_type == "trigger.webhook")
        .ok_or_else(|| ApiError::not_found("webhook"))?;
    let node_path = trigger_path(&node.params).ok_or_else(|| ApiError::not_found("webhook"))?;
    if node_path != path {
        return Err(ApiError::not_found("webhook"));
    }
    let config = TriggerConfig::from_params(&node.params).map_err(ApiError::internal)?;
    let preflight = *method == Method::OPTIONS
        && headers.contains_key(ORIGIN)
        && headers.contains_key("access-control-request-method");
    if !preflight
        && let Some(fixed) = &config.method
        && !fixed.eq_ignore_ascii_case(method.as_str())
    {
        return Err(ApiError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            "This method is not allowed for this address.",
        ));
    }
    Ok(ResolvedHook {
        config,
        path: path.to_owned(),
        workflow_id: listener.workflow_id,
        version_id: None,
        definition: record.draft,
        trigger_node: listener.trigger_node.clone(),
        listener: Some(listener.clone()),
    })
}

async fn handle_event(
    state: &AppState,
    resolved: &ResolvedHook,
    event: HookEvent,
    cors: Option<&str>,
) -> Result<Response, ApiError> {
    let kind = if resolved.listener.is_some() {
        "hook-test"
    } else {
        "hook"
    };
    check_rate_limit(state, kind, &resolved.path, event.client)?;

    let preflight = event.method == Method::OPTIONS
        && event.headers.contains_key(ORIGIN)
        && event.headers.contains_key("access-control-request-method");
    if preflight {
        if cors.is_none() {
            return Err(ApiError::forbidden(
                "origin_not_allowed",
                "This origin is not allowed to call this webhook.",
            ));
        }
        return Ok(preflight_response(&resolved.config, &event.headers));
    }

    let raw_body = match event.body {
        Ok(bytes) => bytes,
        Err(rejection) => return Err(body_error(rejection)),
    };

    let auth = match authenticate(state, &resolved.config, &event.headers, &raw_body).await {
        Ok(auth) => auth,
        Err(Unauthorized { basic }) => return Ok(unauthorized_response(basic)),
    };

    let parsed_body = parse_body(event.headers.get(CONTENT_TYPE), &raw_body)?;
    let item = build_item(
        &event.method,
        &event.headers,
        event.query.as_deref().unwrap_or(""),
        parsed_body,
        event.client,
        &auth,
    );

    if let Some(listener) = &resolved.listener
        && !listen::claim(state, &listener.path, listener.id)
    {
        return Err(ApiError::not_found("webhook"));
    }

    let run_id = RunId::new();
    let request = RunRequest {
        run_id,
        workflow_id: resolved.workflow_id,
        version_id: resolved.version_id,
        definition: resolved.definition.clone(),
        trigger_node: resolved.trigger_node.clone(),
        mode: if resolved.listener.is_some() {
            RunMode::Test
        } else {
            RunMode::Published
        },
        input: vec![item],
        target_node: None,
        reuse: BTreeMap::new(),
        parent: None,
        dedupe_key: None,
    };
    let handle = match state.engine().start(request).await {
        Ok(handle) => handle,
        Err(error) => {
            tracing::warn!(run = %run_id, "could not start a webhook run: {error}");
            return Err(ApiError::internal(error).with_run_id(run_id));
        }
    };

    match resolved.config.response_mode {
        ResponseMode::Immediate => {
            drop(handle);
            Ok(accepted_response(run_id))
        }
        ResponseMode::LastStep => Ok(await_last_step(state, handle).await),
        ResponseMode::RespondStep => Ok(await_respond_step(state, handle).await),
    }
}

fn check_rate_limit(
    state: &AppState,
    kind: &str,
    path: &str,
    client: ClientIp,
) -> Result<(), ApiError> {
    let key = format!(
        "{}\u{0}{kind}\u{0}{path}\u{0}{}",
        state.config().data_dir.to_string_lossy(),
        client.limiter_key()
    );
    let now = state.clock().now();
    let limiter = RATE_LIMITS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = limiter.lock().unwrap_or_else(PoisonError::into_inner);
    if map.len() > MAX_RATE_BUCKETS {
        let window = chrono::Duration::seconds(RATE_LIMIT_WINDOW_SECS);
        map.retain(|_, queue| {
            queue
                .back()
                .is_some_and(|last| now.signed_duration_since(*last) < window)
        });
        if map.len() > MAX_RATE_BUCKETS {
            map.clear();
        }
    }
    let queue = map.entry(key).or_default();
    while let Some(front) = queue.front().copied() {
        if now.signed_duration_since(front).num_seconds() >= RATE_LIMIT_WINDOW_SECS {
            queue.pop_front();
        } else {
            break;
        }
    }
    if queue.len() >= RATE_LIMIT_MAX {
        let oldest = queue.front().copied().unwrap_or(now);
        let elapsed = now.signed_duration_since(oldest).num_seconds().max(0);
        let remaining = (RATE_LIMIT_WINDOW_SECS - elapsed).clamp(1, RATE_LIMIT_WINDOW_SECS);
        return Err(ApiError::rate_limited(remaining as u64));
    }
    queue.push_back(now);
    Ok(())
}

fn apply_cors(mut response: Response, allow: Option<&str>) -> Response {
    let Some(origin) = allow else {
        return response;
    };
    let Ok(value) = HeaderValue::from_str(origin) else {
        return response;
    };
    response.headers_mut().insert(
        HeaderName::from_static("access-control-allow-origin"),
        value,
    );
    if origin != "*" {
        response
            .headers_mut()
            .append(VARY, HeaderValue::from_static("Origin"));
    }
    response
}

fn preflight_response(config: &TriggerConfig, headers: &HeaderMap) -> Response {
    let methods = match &config.method {
        Some(method) => format!("{method}, OPTIONS"),
        None => "GET, POST, PUT, PATCH, DELETE, OPTIONS".to_owned(),
    };
    let requested_headers = headers
        .get("access-control-request-headers")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("authorization, content-type, accept");
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    if let Ok(value) = HeaderValue::from_str(&methods) {
        response.headers_mut().insert(
            HeaderName::from_static("access-control-allow-methods"),
            value,
        );
    }
    if let Ok(value) = HeaderValue::from_str(requested_headers) {
        response.headers_mut().insert(
            HeaderName::from_static("access-control-allow-headers"),
            value,
        );
    }
    response.headers_mut().insert(
        HeaderName::from_static("access-control-max-age"),
        HeaderValue::from_static("600"),
    );
    response
}

fn body_error(rejection: BytesRejection) -> ApiError {
    if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
        ApiError::body_too_large()
    } else {
        ApiError::malformed("The request body could not be read.")
    }
}

fn unauthorized_response(basic: bool) -> Response {
    let mut response = ApiError::new(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "The request is not authorized.",
    )
    .into_response();
    if basic {
        response.headers_mut().insert(
            HeaderName::from_static("www-authenticate"),
            HeaderValue::from_static("Basic realm=\"ironpipe\""),
        );
    }
    response
}

#[derive(Default)]
struct AuthOutcome {
    credential_header: Option<String>,
}

struct Unauthorized {
    basic: bool,
}

async fn load_credential(
    state: &AppState,
    id: Option<&str>,
    expected_type: &str,
    basic: bool,
) -> Result<Credential, Unauthorized> {
    let Some(id) = id else {
        return Err(Unauthorized { basic });
    };
    let credential = state
        .secrets()
        .get(id)
        .await
        .map_err(|_| Unauthorized { basic })?;
    if credential.credential_type != expected_type {
        return Err(Unauthorized { basic });
    }
    Ok(credential)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let left: [u8; 32] = Sha256::digest(left).into();
    let right: [u8; 32] = Sha256::digest(right).into();
    left.as_slice().ct_eq(right.as_slice()).into()
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Option<[u8; 32]> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).ok()?;
    mac.update(data);
    let output = mac.finalize().into_bytes();
    let mut bytes = [0u8; 32];
    // HMAC-SHA256 always produces exactly 32 bytes.
    bytes.copy_from_slice(&output);
    Some(bytes)
}

fn strip_sha256_prefix(text: &str) -> &str {
    let trimmed = text.trim();
    if trimmed.len() >= 7 && trimmed.as_bytes()[..7].eq_ignore_ascii_case(b"sha256=") {
        trimmed.get(7..).unwrap_or("")
    } else {
        trimmed
    }
}

async fn authenticate(
    state: &AppState,
    config: &TriggerConfig,
    headers: &HeaderMap,
    raw_body: &[u8],
) -> Result<AuthOutcome, Unauthorized> {
    match config.authentication {
        AuthKind::None => Ok(AuthOutcome::default()),
        AuthKind::Basic => {
            let basic = true;
            let credential =
                load_credential(state, config.basic_credential.as_deref(), "basic", basic).await?;
            let username = credential.field("username").ok_or(Unauthorized { basic })?;
            let password = credential.field("password").ok_or(Unauthorized { basic })?;
            let header = headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .ok_or(Unauthorized { basic })?;
            let (scheme, encoded) = header.split_once(' ').ok_or(Unauthorized { basic })?;
            if !scheme.eq_ignore_ascii_case("basic") {
                return Err(Unauthorized { basic });
            }
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(encoded.trim())
                .map_err(|_| Unauthorized { basic })?;
            let Some(colon) = decoded.iter().position(|&byte| byte == b':') else {
                return Err(Unauthorized { basic });
            };
            let (provided_user, rest) = decoded.split_at(colon);
            let provided_password = rest.get(1..).unwrap_or_default();
            let user_ok = constant_time_eq(provided_user, username.as_bytes());
            let password_ok = constant_time_eq(provided_password, password.as_bytes());
            if !(user_ok & password_ok) {
                return Err(Unauthorized { basic });
            }
            Ok(AuthOutcome::default())
        }
        AuthKind::Header => {
            let basic = false;
            let credential =
                load_credential(state, config.header_credential.as_deref(), "header", basic)
                    .await?;
            let name = credential.field("name").ok_or(Unauthorized { basic })?;
            let value = credential.field("value").ok_or(Unauthorized { basic })?;
            let header_name = HeaderName::from_bytes(name.trim().as_bytes())
                .map_err(|_| Unauthorized { basic })?;
            let provided = headers.get(&header_name).ok_or(Unauthorized { basic })?;
            if !constant_time_eq(provided.as_bytes(), value.as_bytes()) {
                return Err(Unauthorized { basic });
            }
            Ok(AuthOutcome {
                credential_header: Some(header_name.as_str().to_ascii_lowercase()),
            })
        }
        AuthKind::Hmac => {
            let basic = false;
            let credential =
                load_credential(state, config.hmac_credential.as_deref(), "header", basic).await?;
            let name = credential.field("name").ok_or(Unauthorized { basic })?;
            let secret = credential.field("value").ok_or(Unauthorized { basic })?;
            let header_name = HeaderName::from_bytes(name.trim().as_bytes())
                .map_err(|_| Unauthorized { basic })?;
            let provided = headers
                .get(&header_name)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .ok_or(Unauthorized { basic })?;
            let signature =
                hex::decode(strip_sha256_prefix(provided)).map_err(|_| Unauthorized { basic })?;
            let expected =
                hmac_sha256(secret.as_bytes(), raw_body).ok_or(Unauthorized { basic })?;
            if !constant_time_eq(&expected, &signature) {
                return Err(Unauthorized { basic });
            }
            Ok(AuthOutcome {
                credential_header: Some(header_name.as_str().to_ascii_lowercase()),
            })
        }
    }
}

fn parse_pairs(bytes: &[u8]) -> Value {
    let mut map = Map::new();
    for (key, value) in url::form_urlencoded::parse(bytes) {
        let key = key.into_owned();
        let value = value.into_owned();
        if let Some(existing) = map.remove(&key) {
            let merged = match existing {
                Value::String(first) => {
                    Value::Array(vec![Value::String(first), Value::String(value)])
                }
                Value::Array(mut list) => {
                    list.push(Value::String(value));
                    Value::Array(list)
                }
                other => {
                    map.insert(key.clone(), other);
                    continue;
                }
            };
            map.insert(key, merged);
        } else {
            map.insert(key, Value::String(value));
        }
    }
    Value::Object(map)
}

pub(super) fn parse_body(
    content_type: Option<&HeaderValue>,
    bytes: &[u8],
) -> Result<Value, ApiError> {
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    let essence = content_type
        .and_then(|value| value.to_str().ok())
        .map(|raw| {
            raw.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    if essence == "application/json" || essence.ends_with("+json") {
        serde_json::from_slice(bytes)
            .map_err(|_| ApiError::malformed("The request body is not valid JSON."))
    } else if essence == "application/x-www-form-urlencoded" {
        Ok(parse_pairs(bytes))
    } else {
        String::from_utf8(bytes.to_vec())
            .map(Value::String)
            .map_err(|_| ApiError::malformed("The request body is not valid text."))
    }
}

fn build_item(
    method: &Method,
    headers: &HeaderMap,
    query: &str,
    body: Value,
    client: ClientIp,
    auth: &AuthOutcome,
) -> Item {
    let mut removed = vec![
        "authorization".to_owned(),
        "proxy-authorization".to_owned(),
        "cookie".to_owned(),
    ];
    if let Some(name) = &auth.credential_header {
        removed.push(name.to_ascii_lowercase());
    }

    let mut header_map = Map::new();
    for (name, value) in headers {
        let lower = name.as_str().to_ascii_lowercase();
        if removed.iter().any(|removed| removed == &lower) {
            continue;
        }
        let text = String::from_utf8_lossy(value.as_bytes()).into_owned();
        if let Some(Value::String(existing)) = header_map.get_mut(&lower) {
            existing.push_str(", ");
            existing.push_str(&text);
        } else {
            header_map.insert(lower, Value::String(text));
        }
    }

    let mut json = Map::new();
    json.insert(
        "method".to_owned(),
        Value::String(method.as_str().to_ascii_uppercase()),
    );
    json.insert("headers".to_owned(), Value::Object(header_map));
    json.insert("query".to_owned(), parse_pairs(query.as_bytes()));
    json.insert("body".to_owned(), body);
    json.insert(
        "address".to_owned(),
        client.recorded().map(Value::String).unwrap_or(Value::Null),
    );
    Item::new(json)
}

fn accepted_response(run_id: RunId) -> Response {
    (StatusCode::ACCEPTED, Json(json!({ "run_id": run_id }))).into_response()
}

fn wait_deadline(state: &AppState) -> DateTime<Utc> {
    state.clock().now() + chrono::Duration::seconds(WAIT_LIMIT_SECONDS)
}

enum WaitOutcome {
    Response(Option<TriggerResponse>),
    Result(Result<RunResult, EngineError>),
    Timeout,
}

async fn await_respond_step(state: &AppState, handle: RunHandle) -> Response {
    let RunHandle {
        run_id,
        mut response,
        mut result,
    } = handle;
    let deadline = wait_deadline(state);
    let outcome = tokio::select! {
        response = &mut response => WaitOutcome::Response(response),
        result = &mut result => WaitOutcome::Result(result),
        () = state.clock().sleep_until(deadline) => WaitOutcome::Timeout,
    };
    match outcome {
        WaitOutcome::Timeout => accepted_response(run_id),
        WaitOutcome::Response(Some(response)) => render_response(response),
        WaitOutcome::Response(None) => ended_without_response(run_id, result.await),
        WaitOutcome::Result(result) => match response.await {
            Some(response) => render_response(response),
            None => ended_without_response(run_id, result),
        },
    }
}

async fn await_last_step(state: &AppState, handle: RunHandle) -> Response {
    let RunHandle {
        run_id,
        mut response,
        mut result,
    } = handle;
    let deadline = wait_deadline(state);
    let outcome = tokio::select! {
        response = &mut response => WaitOutcome::Response(response),
        result = &mut result => WaitOutcome::Result(result),
        () = state.clock().sleep_until(deadline) => WaitOutcome::Timeout,
    };
    match outcome {
        WaitOutcome::Timeout => accepted_response(run_id),
        WaitOutcome::Response(Some(response)) => render_response(response),
        WaitOutcome::Response(None) => ended_last_step(run_id, result.await),
        WaitOutcome::Result(result) => match response.await {
            Some(response) => render_response(response),
            None => ended_last_step(run_id, result),
        },
    }
}

fn run_failed_response(run_id: RunId, code: &str, message: &str) -> Response {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, code, message)
        .with_run_id(run_id)
        .into_response()
}

fn status_failure_response(run_id: RunId, status: RunStatus) -> Response {
    match status {
        RunStatus::Failed => run_failed_response(run_id, "run_failed", "The workflow failed."),
        RunStatus::Cancelled => {
            run_failed_response(run_id, "run_cancelled", "The workflow was cancelled.")
        }
        _ => run_failed_response(run_id, "run_failed", "The workflow ended without a result."),
    }
}

fn ended_without_response(run_id: RunId, result: Result<RunResult, EngineError>) -> Response {
    match result {
        Ok(run_result) => match run_result.status {
            RunStatus::Success => run_failed_response(
                run_id,
                "no_response",
                "The workflow ended without sending a response. Add a Respond step or choose another response mode.",
            ),
            status => status_failure_response(run_id, status),
        },
        Err(error) => ApiError::internal(error)
            .with_run_id(run_id)
            .into_response(),
    }
}

fn ended_last_step(run_id: RunId, result: Result<RunResult, EngineError>) -> Response {
    match result {
        Ok(run_result) => match run_result.status {
            RunStatus::Success => last_step_response(run_result.output),
            status => status_failure_response(run_id, status),
        },
        Err(error) => ApiError::internal(error)
            .with_run_id(run_id)
            .into_response(),
    }
}

fn last_step_response(output: Vec<Item>) -> Response {
    let value = if output.len() == 1 {
        output
            .into_iter()
            .next()
            .map_or_else(|| Value::Array(Vec::new()), |item| Value::Object(item.json))
    } else {
        Value::Array(
            output
                .into_iter()
                .map(|item| Value::Object(item.json))
                .collect(),
        )
    };
    match serde_json::to_vec(&value) {
        Ok(bytes) => {
            let mut response = Response::new(Body::from(bytes));
            *response.status_mut() = StatusCode::OK;
            response
                .headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            response
        }
        Err(error) => ApiError::internal(error).into_response(),
    }
}

fn is_blocked_response_header(name: &str) -> bool {
    matches!(
        name,
        "connection"
            | "content-length"
            | "host"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "proxy-connection"
            | "set-cookie"
            | "set-cookie2"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

fn render_response(response: TriggerResponse) -> Response {
    let TriggerResponse {
        status,
        headers,
        body,
    } = response;
    let Ok(mut status_code) = StatusCode::from_u16(status) else {
        return ApiError::internal(format!("invalid webhook response status {status}"))
            .into_response();
    };
    let (bytes, default_content_type, redirect) = match body {
        ResponseBody::Empty => (Vec::new(), None, None),
        ResponseBody::Json(value) => match serde_json::to_vec(&value) {
            Ok(bytes) => (bytes, Some("application/json"), None),
            Err(error) => return ApiError::internal(error).into_response(),
        },
        ResponseBody::Text(text) => (text.into_bytes(), Some("text/plain; charset=utf-8"), None),
        ResponseBody::Redirect(url) => {
            if status_code == StatusCode::OK {
                status_code = StatusCode::FOUND;
            }
            (Vec::new(), None, Some(url))
        }
    };
    let mut output = Response::new(Body::from(bytes));
    *output.status_mut() = status_code;
    for (name, value) in headers {
        let Ok(header_name) = HeaderName::from_bytes(name.as_bytes()) else {
            continue;
        };
        if is_blocked_response_header(header_name.as_str()) {
            continue;
        }
        if redirect.is_some() && header_name == LOCATION {
            continue;
        }
        let Ok(header_value) = HeaderValue::from_str(&value) else {
            continue;
        };
        output.headers_mut().append(header_name, header_value);
    }
    if let Some(url) = redirect {
        match HeaderValue::from_str(&url) {
            Ok(value) => {
                output.headers_mut().insert(LOCATION, value);
            }
            Err(_) => {
                return ApiError::internal("the redirect response has an invalid address")
                    .into_response();
            }
        }
    }
    if !output.headers().contains_key(CONTENT_TYPE)
        && let Some(content_type) = default_content_type
        && let Ok(value) = HeaderValue::from_str(content_type)
    {
        output.headers_mut().insert(CONTENT_TYPE, value);
    }
    output
}
