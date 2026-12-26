use std::fmt;

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::StoreError;
use crate::{SessionId, TokenId};

/// A hash of a random token. The token itself is never stored. `Debug` hides the hash.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TokenHash(pub Vec<u8>);

impl fmt::Debug for TokenHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenHash([redacted])")
    }
}

/// The single owner account.
#[derive(Clone, PartialEq, Eq)]
pub struct Owner {
    /// Full name; empty for owners created before profiles existed.
    pub full_name: String,
    /// Email address; empty for owners created before profiles existed.
    pub email: String,
    /// Argon2id hash in PHC text form.
    pub password_hash: String,
    /// Setup time.
    pub created_at: DateTime<Utc>,
}

impl fmt::Debug for Owner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Owner")
            .field("created_at", &self.created_at)
            .finish_non_exhaustive()
    }
}

/// A signed-in browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// ID.
    pub id: SessionId,
    /// Hash of the cookie token.
    pub token_hash: TokenHash,
    /// Sign-in time.
    pub created_at: DateTime<Utc>,
    /// End of validity; the caller checks it.
    pub expires_at: DateTime<Utc>,
    /// Last request.
    pub last_seen_at: DateTime<Utc>,
    /// Browser.
    pub user_agent: Option<String>,
    /// Client address.
    pub ip: Option<String>,
}

/// An API token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiToken {
    /// ID.
    pub id: TokenId,
    /// Name.
    pub name: String,
    /// Hash of the token.
    pub token_hash: TokenHash,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Last use.
    pub last_used_at: Option<DateTime<Utc>>,
}

/// The owner, sessions, and API tokens.
#[async_trait]
pub trait AuthStore: Send + Sync {
    /// Creates the owner. Only the first call ever succeeds, also under concurrency;
    /// later ones get [`StoreError::AlreadyExists`].
    async fn create_owner(&self, owner: Owner) -> Result<(), StoreError>;

    /// The owner, once set up.
    async fn owner(&self) -> Result<Option<Owner>, StoreError>;

    /// Replaces the full name and email; [`StoreError::NotFound`] before setup.
    /// The caller validates them.
    async fn set_profile(&self, full_name: String, email: String) -> Result<(), StoreError>;

    /// Changes the password.
    async fn set_password_hash(&self, hash: String) -> Result<(), StoreError>;

    /// Adds a session; [`StoreError::AlreadyExists`] for a used ID or hash.
    async fn create_session(&self, session: Session) -> Result<(), StoreError>;

    /// Finds a session, expired or not.
    async fn find_session(&self, hash: &TokenHash) -> Result<Option<Session>, StoreError>;

    /// Sessions, ordered by ID.
    async fn list_sessions(&self) -> Result<Vec<Session>, StoreError>;

    /// Updates the last request time.
    async fn touch_session(&self, id: SessionId, at: DateTime<Utc>) -> Result<(), StoreError>;

    /// Ends a session.
    async fn delete_session(&self, id: SessionId) -> Result<(), StoreError>;

    /// Ends every session except `keep`, and returns how many.
    async fn delete_sessions_except(&self, keep: Option<SessionId>) -> Result<u64, StoreError>;

    /// Removes sessions with `expires_at <= now`, and returns how many.
    async fn delete_expired_sessions(&self, now: DateTime<Utc>) -> Result<u64, StoreError>;

    /// Adds an API token; [`StoreError::AlreadyExists`] for a used ID or hash.
    async fn create_token(&self, token: ApiToken) -> Result<(), StoreError>;

    /// Finds a token.
    async fn find_token(&self, hash: &TokenHash) -> Result<Option<ApiToken>, StoreError>;

    /// Tokens, ordered by ID.
    async fn list_tokens(&self) -> Result<Vec<ApiToken>, StoreError>;

    /// Updates the last use.
    async fn touch_token(&self, id: TokenId, at: DateTime<Utc>) -> Result<(), StoreError>;

    /// Revokes a token.
    async fn delete_token(&self, id: TokenId) -> Result<(), StoreError>;
}
