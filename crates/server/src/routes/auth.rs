//! Routes of the `auth` API area.

use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
};
use axum_extra::extract::cookie::CookieJar;
use chrono::{DateTime, Utc};
use ironpipe_core::{
    Issue, SessionId, TokenId,
    store::{ApiToken, StoreError},
};
use serde::{Deserialize, Serialize};

use crate::{
    auth::{
        AuthContext, MAX_PASSWORD_BYTES, clear_session_cookie, generate_api_token, hash_password,
        new_api_token, session_cookie, start_session, user_agent, validate_password,
        verify_password,
    },
    error::{ApiError, ApiJson},
    middleware::ClientIp,
    state::AppState,
};

/// The signed-in owner's view of the server.
#[derive(Debug, Serialize)]
pub(crate) struct Me {
    /// Owner's full name; empty until set on a migrated server.
    pub(crate) full_name: String,
    /// Owner's email; empty until set on a migrated server.
    pub(crate) email: String,
    /// Workspace timezone.
    pub(crate) timezone: String,
}

const MAX_NAME_CHARS: usize = 120;
const MIN_EMAIL_CHARS: usize = 3;
const MAX_EMAIL_CHARS: usize = 254;

/// The editable owner profile.
#[derive(Default, Deserialize)]
pub(crate) struct Profile {
    #[serde(default)]
    pub(crate) full_name: String,
    #[serde(default)]
    pub(crate) email: String,
}

impl Profile {
    /// Trims both fields and reports what is wrong with them.
    pub(crate) fn validate(&mut self) -> Vec<Issue> {
        self.full_name = self.full_name.trim().to_owned();
        self.email = self.email.trim().to_owned();
        let mut issues = Vec::new();
        if !(1..=MAX_NAME_CHARS).contains(&self.full_name.chars().count()) {
            issues.push(issue(
                "full_name",
                format!("Enter your full name, up to {MAX_NAME_CHARS} characters."),
            ));
        }
        if !is_email(&self.email) {
            issues.push(issue(
                "email",
                "Enter a valid email, such as ada@example.com.",
            ));
        }
        issues
    }
}

fn is_email(email: &str) -> bool {
    (MIN_EMAIL_CHARS..=MAX_EMAIL_CHARS).contains(&email.chars().count())
        && !email.contains(|c: char| c.is_whitespace() || c.is_control())
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && !domain.contains('@')
                && domain.contains('.')
                && domain.split('.').all(|label| !label.is_empty())
        })
}

/// A field error for [`ApiError::validation`].
pub(crate) fn issue(path: &str, message: impl Into<String>) -> Issue {
    Issue {
        path: path.to_owned(),
        node_id: None,
        message: message.into(),
    }
}

#[derive(Debug, Default, Deserialize)]
struct LoginRequest {
    #[serde(default)]
    password: String,
}

#[derive(Debug, Default, Deserialize)]
struct PasswordRequest {
    #[serde(default)]
    current_password: String,
    #[serde(default)]
    new_password: String,
}

#[derive(Debug, Serialize)]
struct SessionView {
    id: SessionId,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    user_agent: Option<String>,
    ip: Option<String>,
    current: bool,
}

#[derive(Debug, Serialize)]
struct TokenView {
    id: TokenId,
    name: String,
    created_at: DateTime<Utc>,
    last_used_at: Option<DateTime<Utc>>,
}

impl From<ApiToken> for TokenView {
    fn from(token: ApiToken) -> Self {
        Self {
            id: token.id,
            name: token.name,
            created_at: token.created_at,
            last_used_at: token.last_used_at,
        }
    }
}

#[derive(Debug, Serialize)]
struct CreatedTokenView {
    #[serde(flatten)]
    token: TokenView,
    value: String,
}

#[derive(Debug, Default, Deserialize)]
struct TokenRequest {
    #[serde(default)]
    name: String,
}

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/me", get(me).put(update_me))
        .route("/api/password", post(change_password))
        .route("/api/sessions", get(list_sessions))
        .route("/api/sessions/{id}", delete(delete_session))
        .route("/api/tokens", get(list_tokens).post(create_token))
        .route("/api/tokens/{id}", delete(delete_token))
}

async fn login(
    State(state): State<AppState>,
    client: ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    ApiJson(request): ApiJson<LoginRequest>,
) -> Result<(CookieJar, Json<Me>), ApiError> {
    let Some(owner) = state.store().owner().await? else {
        return Err(ApiError::conflict(
            "setup_required",
            "ironpipe is not set up yet. Create the account first.",
        ));
    };
    if request.password.is_empty() {
        return Err(ApiError::field("password", "Enter your password."));
    }
    let key = client.limiter_key();
    let now = state.clock().now();
    if let Err(wait) = state.limiter().begin_attempt("login", &key, now) {
        return Err(ApiError::rate_limited(wait.as_secs().max(1)));
    }
    if request.password.len() > MAX_PASSWORD_BYTES {
        return Err(ApiError::wrong_password());
    }
    if !verify_password(request.password, owner.password_hash).await? {
        return Err(ApiError::wrong_password());
    }
    state.limiter().clear("login", &key);
    state.store().delete_expired_sessions(now).await?;
    let token = start_session(&state, user_agent(&headers), client.recorded()).await?;
    let timezone = state.timezone().await?;
    let jar = jar.add(session_cookie(state.config(), token));
    Ok((
        jar,
        Json(Me {
            full_name: owner.full_name,
            email: owner.email,
            timezone,
        }),
    ))
}

async fn logout(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    jar: CookieJar,
) -> Result<(CookieJar, StatusCode), ApiError> {
    if let Some(session_id) = auth.session_id {
        match state.store().delete_session(session_id).await {
            Ok(()) | Err(StoreError::NotFound { .. }) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok((
        jar.add(clear_session_cookie(state.config())),
        StatusCode::NO_CONTENT,
    ))
}

async fn me(State(state): State<AppState>) -> Result<Json<Me>, ApiError> {
    let owner = state
        .store()
        .owner()
        .await?
        .ok_or_else(|| ApiError::internal("the owner account is missing"))?;
    let timezone = state.timezone().await?;
    Ok(Json(Me {
        full_name: owner.full_name,
        email: owner.email,
        timezone,
    }))
}

async fn update_me(
    State(state): State<AppState>,
    ApiJson(mut profile): ApiJson<Profile>,
) -> Result<Json<Me>, ApiError> {
    let issues = profile.validate();
    if !issues.is_empty() {
        return Err(ApiError::validation(
            "Fix the highlighted fields and try again.",
            issues,
        ));
    }
    let timezone = state.timezone().await?;
    state
        .store()
        .set_profile(profile.full_name.clone(), profile.email.clone())
        .await?;
    Ok(Json(Me {
        full_name: profile.full_name,
        email: profile.email,
        timezone,
    }))
}

async fn change_password(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    ApiJson(request): ApiJson<PasswordRequest>,
) -> Result<StatusCode, ApiError> {
    let owner = state
        .store()
        .owner()
        .await?
        .ok_or_else(|| ApiError::internal("the owner account is missing"))?;
    if request.current_password.is_empty() {
        return Err(ApiError::field(
            "current_password",
            "Enter your current password.",
        ));
    }
    if request.current_password.len() > MAX_PASSWORD_BYTES {
        return Err(ApiError::field(
            "current_password",
            "That password is not correct.",
        ));
    }
    if !verify_password(request.current_password, owner.password_hash).await? {
        return Err(ApiError::field(
            "current_password",
            "That password is not correct.",
        ));
    }
    if let Err(message) = validate_password(&request.new_password) {
        return Err(ApiError::field("new_password", message));
    }
    let hash = hash_password(request.new_password).await?;
    state.store().set_password_hash(hash).await?;
    state
        .store()
        .delete_sessions_except(auth.session_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_sessions(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
) -> Result<Json<Vec<SessionView>>, ApiError> {
    let now = state.clock().now();
    state.store().delete_expired_sessions(now).await?;
    let sessions = state.store().list_sessions().await?;
    let views = sessions
        .into_iter()
        .filter(|session| session.expires_at > now)
        .map(|session| SessionView {
            id: session.id,
            created_at: session.created_at,
            expires_at: session.expires_at,
            last_seen_at: session.last_seen_at,
            user_agent: session.user_agent,
            ip: session.ip,
            current: auth.session_id == Some(session.id),
        })
        .collect();
    Ok(Json(views))
}

async fn delete_session(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Path(id): Path<String>,
    jar: CookieJar,
) -> Result<(CookieJar, StatusCode), ApiError> {
    let id: SessionId = id.parse().map_err(|_| ApiError::not_found("session"))?;
    match state.store().delete_session(id).await {
        Ok(()) => {}
        Err(StoreError::NotFound { .. }) => return Err(ApiError::not_found("session")),
        Err(error) => return Err(error.into()),
    }
    let jar = if auth.session_id == Some(id) {
        jar.add(clear_session_cookie(state.config()))
    } else {
        jar
    };
    Ok((jar, StatusCode::NO_CONTENT))
}

async fn list_tokens(State(state): State<AppState>) -> Result<Json<Vec<TokenView>>, ApiError> {
    let tokens = state.store().list_tokens().await?;
    Ok(Json(tokens.into_iter().map(TokenView::from).collect()))
}

async fn create_token(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<TokenRequest>,
) -> Result<(StatusCode, Json<CreatedTokenView>), ApiError> {
    let name = request.name.trim();
    if name.is_empty() {
        return Err(ApiError::field("name", "Enter a name for the token."));
    }
    if name.chars().count() > 100 {
        return Err(ApiError::field("name", "Use at most 100 characters."));
    }
    let value = generate_api_token();
    let now = state.clock().now();
    let token = new_api_token(name.to_owned(), &value, now);
    state.store().create_token(token.clone()).await?;
    let view = TokenView::from(token);
    Ok((
        StatusCode::CREATED,
        Json(CreatedTokenView { token: view, value }),
    ))
}

async fn delete_token(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id: TokenId = id.parse().map_err(|_| ApiError::not_found("token"))?;
    match state.store().delete_token(id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(StoreError::NotFound { .. }) => Err(ApiError::not_found("token")),
        Err(error) => Err(error.into()),
    }
}
