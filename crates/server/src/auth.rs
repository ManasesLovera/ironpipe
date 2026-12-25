//! Owner, sessions, API tokens, passwords, and sign-in rate limits.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use argon2::{Argon2, PasswordHasher as _, PasswordVerifier as _};
use axum::http::{HeaderMap, header::AUTHORIZATION};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use chrono::{DateTime, Utc};
use ironpipe_core::{
    SessionId, TokenId,
    store::{ApiToken, AuthStore, Session, StoreError, TokenHash},
};
use ironpipe_store::SqliteStore;
use zeroize::Zeroizing;

use crate::{config::Config, error::ApiError, secrets::hash_token, state::AppState};

/// Name of the session cookie.
pub(crate) const SESSION_COOKIE: &str = "ironpipe_session";
/// Length of a session in days.
pub(crate) const SESSION_TTL_DAYS: i64 = 30;
/// How often a session or token's last-use time is written.
const TOUCH_INTERVAL_SECS: i64 = 60;
/// Shortest accepted password in characters.
pub(crate) const MIN_PASSWORD_CHARS: usize = 8;
/// Longest accepted password in bytes.
pub(crate) const MAX_PASSWORD_BYTES: usize = 1024;
/// Failed sign-in attempts allowed in one window.
const LOGIN_MAX_FAILURES: usize = 5;
/// Length of the sign-in rate-limit window in seconds.
const LOGIN_WINDOW_SECS: i64 = 60;

/// How the current request was authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AuthContext {
    /// The signed-in browser, when authenticated by a session cookie.
    pub(crate) session_id: Option<SessionId>,
    /// The API token, when authenticated by a bearer token.
    pub(crate) token_id: Option<TokenId>,
}

impl AuthContext {
    /// Whether the request was authenticated by a session cookie.
    pub(crate) fn via_cookie(self) -> bool {
        self.session_id.is_some()
    }
}

/// Generates a random token, base64url without padding.
pub(crate) fn random_token() -> String {
    let bytes: [u8; 32] = rand::random();
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Validates a new password.
pub(crate) fn validate_password(password: &str) -> Result<(), &'static str> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err("Use at least 8 characters.");
    }
    if password.len() > MAX_PASSWORD_BYTES {
        return Err("The password is too long.");
    }
    Ok(())
}

async fn hash_password_raw(password: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let password = Zeroizing::new(password);
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|hash| hash.to_string())
            .map_err(|error| format!("password hashing failed: {error}"))
    })
    .await
    .map_err(|error| format!("password task failed: {error}"))?
}

/// Hashes a password with Argon2id on the blocking pool.
pub(crate) async fn hash_password(password: String) -> Result<String, ApiError> {
    hash_password_raw(password)
        .await
        .map_err(ApiError::internal)
}

/// A failure of [`reset_password`].
#[derive(Debug, thiserror::Error)]
pub enum ResetPasswordError {
    /// There is no database at the given path.
    #[error("no database found at {path}")]
    DatabaseMissing {
        /// The path that was checked.
        path: PathBuf,
    },
    /// The database exists but the owner account has not been created.
    #[error("ironpipe is not set up yet. Start the server and finish setup first.")]
    NotSetUp,
    /// The new password does not follow the password rules.
    #[error("{0}")]
    InvalidPassword(String),
    /// The password could not be hashed.
    #[error("could not hash the new password: {0}")]
    Hash(String),
    /// The database failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Replaces the owner password in an existing database and signs out every
/// session. Used by `ironpipe reset-password` for local recovery.
///
/// # Errors
///
/// Returns an error if the database is missing, setup has not been completed, the
/// password is too short or too long, or storage fails.
pub async fn reset_password(db_path: &Path, new_password: &str) -> Result<(), ResetPasswordError> {
    if !db_path.exists() {
        return Err(ResetPasswordError::DatabaseMissing {
            path: db_path.to_path_buf(),
        });
    }
    let store = SqliteStore::open(db_path).await?;
    if store.owner().await?.is_none() {
        return Err(ResetPasswordError::NotSetUp);
    }
    validate_password(new_password)
        .map_err(|message| ResetPasswordError::InvalidPassword(message.to_owned()))?;
    let hash = hash_password_raw(new_password.to_owned())
        .await
        .map_err(ResetPasswordError::Hash)?;
    store.set_password_hash(hash).await?;
    store.delete_sessions_except(None).await?;
    Ok(())
}

/// Verifies a password against an Argon2id PHC hash on the blocking pool.
pub(crate) async fn verify_password(password: String, hash: String) -> Result<bool, ApiError> {
    tokio::task::spawn_blocking(move || {
        let password = Zeroizing::new(password);
        Ok::<bool, ApiError>(
            Argon2::default()
                .verify_password(password.as_bytes(), hash.as_str())
                .is_ok(),
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("password task failed: {error}")))?
}

/// Checks credentials in the request and returns who made it.
pub(crate) async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<AuthContext, ApiError> {
    if let Some(value) = headers.get(AUTHORIZATION) {
        let text = value.to_str().map_err(|_| ApiError::unauthenticated())?;
        let (scheme, token) = text.split_once(' ').ok_or_else(ApiError::unauthenticated)?;
        let token = token.trim();
        if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
            return Err(ApiError::unauthenticated());
        }
        let hash = TokenHash(hash_token(token));
        let token_row = state
            .store()
            .find_token(&hash)
            .await?
            .ok_or_else(ApiError::unauthenticated)?;
        let now = state.clock().now();
        if token_row
            .last_used_at
            .is_none_or(|at| now - at >= chrono::Duration::seconds(TOUCH_INTERVAL_SECS))
        {
            state.store().touch_token(token_row.id, now).await?;
        }
        return Ok(AuthContext {
            session_id: None,
            token_id: Some(token_row.id),
        });
    }

    let jar = CookieJar::from_headers(headers);
    let token = jar
        .get(SESSION_COOKIE)
        .map(|cookie| cookie.value().to_owned())
        .ok_or_else(ApiError::unauthenticated)?;
    let hash = TokenHash(hash_token(&token));
    let session = state
        .store()
        .find_session(&hash)
        .await?
        .ok_or_else(ApiError::unauthenticated)?;
    let now = state.clock().now();
    if session.expires_at <= now {
        if let Err(error) = state.store().delete_session(session.id).await {
            tracing::warn!("could not remove expired session: {error}");
        }
        return Err(ApiError::unauthenticated());
    }
    if now - session.last_seen_at >= chrono::Duration::seconds(TOUCH_INTERVAL_SECS) {
        state.store().touch_session(session.id, now).await?;
    }
    Ok(AuthContext {
        session_id: Some(session.id),
        token_id: None,
    })
}

/// Creates a session and returns the plaintext cookie token. Only its hash is stored.
pub(crate) async fn start_session(
    state: &AppState,
    user_agent: Option<String>,
    ip: Option<String>,
) -> Result<String, ApiError> {
    let token = random_token();
    let now = state.clock().now();
    let session = Session {
        id: SessionId::new(),
        token_hash: TokenHash(hash_token(&token)),
        created_at: now,
        expires_at: now + chrono::Duration::days(SESSION_TTL_DAYS),
        last_seen_at: now,
        user_agent: user_agent.map(|value| value.chars().take(256).collect()),
        ip,
    };
    state.store().create_session(session).await?;
    Ok(token)
}

/// Reads the browser's user agent, if it is valid text.
pub(crate) fn user_agent(headers: &HeaderMap) -> Option<String> {
    headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// Builds the session cookie with the attributes from the security rules.
pub(crate) fn session_cookie(config: &Config, token: String) -> Cookie<'static> {
    cookie_with_max_age(config, token, SESSION_TTL_DAYS * 24 * 60 * 60)
}

/// Builds a cookie that clears the session cookie.
pub(crate) fn clear_session_cookie(config: &Config) -> Cookie<'static> {
    cookie_with_max_age(config, String::new(), 0)
}

fn cookie_with_max_age(config: &Config, value: String, seconds: i64) -> Cookie<'static> {
    let mut builder = Cookie::build((SESSION_COOKIE, value))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(config.cookie_secure());
    if let Ok(max_age) = std::time::Duration::from_secs(seconds.max(0) as u64).try_into() {
        builder = builder.max_age(max_age);
    }
    builder.build()
}

/// Generates an API token value. Only its hash is stored.
pub(crate) fn generate_api_token() -> String {
    format!("ip_{}", random_token())
}

/// Hashes a session or API token for storage and lookup.
pub(crate) fn token_hash(token: &str) -> TokenHash {
    TokenHash(hash_token(token))
}

/// Builds a stored API token record.
pub(crate) fn new_api_token(name: String, value: &str, now: DateTime<Utc>) -> ApiToken {
    ApiToken {
        id: TokenId::new(),
        name,
        token_hash: token_hash(value),
        created_at: now,
        last_used_at: None,
    }
}

/// Tracks recent failed sign-in and setup-code attempts per client.
#[derive(Debug, Default)]
pub(crate) struct RateLimiter {
    failures: Mutex<HashMap<String, VecDeque<DateTime<Utc>>>>,
}

impl RateLimiter {
    /// An empty limiter.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Reserves one attempt for the client, atomically checking and counting it.
    ///
    /// Call this before any slow work such as password hashing. An attempt stays
    /// counted until [`RateLimiter::clear`] removes it after a success, so a burst
    /// of concurrent requests cannot observe fewer failures than are in flight.
    /// Returns how long to wait when the client has reached the limit.
    pub(crate) fn begin_attempt(
        &self,
        scope: &str,
        client: &str,
        now: DateTime<Utc>,
    ) -> Result<(), std::time::Duration> {
        let key = rate_key(scope, client);
        let mut failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        prune(&mut failures, now);
        if let Some(queue) = failures.get(&key)
            && queue.len() >= LOGIN_MAX_FAILURES
        {
            let oldest = queue.front().copied().unwrap_or(now);
            let elapsed = now.signed_duration_since(oldest).num_seconds().max(0);
            let remaining = (LOGIN_WINDOW_SECS - elapsed).clamp(1, LOGIN_WINDOW_SECS) as u64;
            return Err(std::time::Duration::from_secs(remaining));
        }
        if failures.len() >= 4096 {
            failures.clear();
        }
        failures.entry(key).or_default().push_back(now);
        Ok(())
    }

    /// Clears the failures after a successful attempt.
    pub(crate) fn clear(&self, scope: &str, client: &str) {
        let key = rate_key(scope, client);
        self.failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&key);
    }
}

fn rate_key(scope: &str, client: &str) -> String {
    format!("{scope}\0{client}")
}

fn prune(failures: &mut HashMap<String, VecDeque<DateTime<Utc>>>, now: DateTime<Utc>) {
    let window = chrono::Duration::seconds(LOGIN_WINDOW_SECS);
    failures.retain(|_, queue| {
        while let Some(front) = queue.front() {
            if now.signed_duration_since(*front) >= window {
                queue.pop_front();
            } else {
                break;
            }
        }
        !queue.is_empty()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_rules() {
        assert!(validate_password("short").is_err());
        assert!(validate_password("long enough").is_ok());
        assert!(validate_password(&"x".repeat(MAX_PASSWORD_BYTES + 1)).is_err());
    }

    #[test]
    fn rate_limiter_blocks_after_the_limit_and_forgets_old_failures() {
        let limiter = RateLimiter::new();
        let mut now = DateTime::from_timestamp(1_767_225_600, 0).expect("valid timestamp");
        for _ in 0..LOGIN_MAX_FAILURES {
            assert!(limiter.begin_attempt("login", "127.0.0.1", now).is_ok());
        }
        let wait = limiter
            .begin_attempt("login", "127.0.0.1", now)
            .expect_err("limited");
        assert!(wait.as_secs() >= 59);
        // Other clients and scopes are independent.
        assert!(limiter.begin_attempt("login", "127.0.0.2", now).is_ok());
        assert!(limiter.begin_attempt("setup", "127.0.0.1", now).is_ok());

        limiter.clear("login", "127.0.0.1");
        assert!(limiter.begin_attempt("login", "127.0.0.1", now).is_ok());
        // The reserved attempt is counted until cleared, so the limit holds again.
        for _ in 1..LOGIN_MAX_FAILURES {
            assert!(limiter.begin_attempt("login", "127.0.0.1", now).is_ok());
        }
        assert!(limiter.begin_attempt("login", "127.0.0.1", now).is_err());

        now += chrono::Duration::seconds(LOGIN_WINDOW_SECS);
        assert!(limiter.begin_attempt("login", "127.0.0.1", now).is_ok());
    }

    #[tokio::test]
    async fn password_hash_round_trip() {
        let hash = hash_password("correct horse battery".to_owned())
            .await
            .unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(
            verify_password("correct horse battery".to_owned(), hash.clone())
                .await
                .unwrap()
        );
        assert!(!verify_password("wrong".to_owned(), hash).await.unwrap());
    }
}
