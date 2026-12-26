//! `AuthStore` implementation for SQLite.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use ironpipe_core::store::{ApiToken, AuthStore, Owner, Session, StoreError, TokenHash};
use ironpipe_core::{SessionId, TokenId};
use sqlx::sqlite::SqliteRow;

use crate::SqliteStore;
use crate::util::{
    blob, from_ms, from_ms_opt, int, int_opt, map_sqlx, map_unique, parse_id, text, text_opt,
    to_ms, truncate,
};

fn decode_session(row: &SqliteRow) -> Result<Session, StoreError> {
    Ok(Session {
        id: parse_id(&text(row, "id")?)?,
        token_hash: TokenHash(blob(row, "token_hash")?),
        created_at: from_ms(int(row, "created_at")?)?,
        expires_at: from_ms(int(row, "expires_at")?)?,
        last_seen_at: from_ms(int(row, "last_seen_at")?)?,
        user_agent: text_opt(row, "user_agent")?,
        ip: text_opt(row, "ip")?,
    })
}

fn decode_token(row: &SqliteRow) -> Result<ApiToken, StoreError> {
    Ok(ApiToken {
        id: parse_id(&text(row, "id")?)?,
        name: text(row, "name")?,
        token_hash: TokenHash(blob(row, "token_hash")?),
        created_at: from_ms(int(row, "created_at")?)?,
        last_used_at: from_ms_opt(int_opt(row, "last_used_at")?)?,
    })
}

#[async_trait]
impl AuthStore for SqliteStore {
    async fn create_owner(&self, owner: Owner) -> Result<(), StoreError> {
        sqlx::query("INSERT INTO owner (id, full_name, email, password_hash, created_at) VALUES (1, ?, ?, ?, ?)")
            .bind(&owner.full_name)
            .bind(&owner.email)
            .bind(&owner.password_hash)
            .bind(to_ms(truncate(owner.created_at)))
            .execute(self.writer())
            .await
            .map_err(|e| map_unique(e, "owner"))?;

        Ok(())
    }

    async fn owner(&self) -> Result<Option<Owner>, StoreError> {
        let row = sqlx::query(
            "SELECT full_name, email, password_hash, created_at FROM owner WHERE id = 1",
        )
        .fetch_optional(self.reader())
        .await
        .map_err(map_sqlx)?;

        match row {
            Some(row) => Ok(Some(Owner {
                full_name: text(&row, "full_name")?,
                email: text(&row, "email")?,
                password_hash: text(&row, "password_hash")?,
                created_at: from_ms(int(&row, "created_at")?)?,
            })),
            None => Ok(None),
        }
    }

    async fn set_profile(&self, full_name: String, email: String) -> Result<(), StoreError> {
        let result = sqlx::query("UPDATE owner SET full_name = ?, email = ? WHERE id = 1")
            .bind(&full_name)
            .bind(&email)
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;

        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("owner", ""));
        }
        Ok(())
    }

    async fn set_password_hash(&self, hash: String) -> Result<(), StoreError> {
        let result = sqlx::query("UPDATE owner SET password_hash = ? WHERE id = 1")
            .bind(&hash)
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;

        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("owner", ""));
        }
        Ok(())
    }

    async fn create_session(&self, session: Session) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO sessions (id, token_hash, created_at, expires_at, last_seen_at, user_agent, ip) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(session.id.to_string())
        .bind(session.token_hash.0.as_slice())
        .bind(to_ms(truncate(session.created_at)))
        .bind(to_ms(truncate(session.expires_at)))
        .bind(to_ms(truncate(session.last_seen_at)))
        .bind(session.user_agent.as_deref())
        .bind(session.ip.as_deref())
        .execute(self.writer())
        .await
        .map_err(|e| map_unique(e, "session"))?;

        Ok(())
    }

    async fn find_session(&self, hash: &TokenHash) -> Result<Option<Session>, StoreError> {
        let row = sqlx::query(
            "SELECT id, token_hash, created_at, expires_at, last_seen_at, user_agent, ip \
             FROM sessions WHERE token_hash = ?",
        )
        .bind(hash.0.as_slice())
        .fetch_optional(self.reader())
        .await
        .map_err(map_sqlx)?;

        row.as_ref().map(decode_session).transpose()
    }

    async fn list_sessions(&self) -> Result<Vec<Session>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, token_hash, created_at, expires_at, last_seen_at, user_agent, ip \
             FROM sessions ORDER BY id ASC",
        )
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?;

        rows.iter().map(decode_session).collect()
    }

    async fn touch_session(&self, id: SessionId, at: DateTime<Utc>) -> Result<(), StoreError> {
        let result = sqlx::query("UPDATE sessions SET last_seen_at = ? WHERE id = ?")
            .bind(to_ms(truncate(at)))
            .bind(id.to_string())
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;

        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("session", id));
        }
        Ok(())
    }

    async fn delete_session(&self, id: SessionId) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(id.to_string())
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;

        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("session", id));
        }
        Ok(())
    }

    async fn delete_sessions_except(&self, keep: Option<SessionId>) -> Result<u64, StoreError> {
        let result = match keep {
            Some(id) => sqlx::query("DELETE FROM sessions WHERE id != ?")
                .bind(id.to_string())
                .execute(self.writer())
                .await
                .map_err(map_sqlx)?,
            None => sqlx::query("DELETE FROM sessions")
                .execute(self.writer())
                .await
                .map_err(map_sqlx)?,
        };
        Ok(result.rows_affected())
    }

    async fn delete_expired_sessions(&self, now: DateTime<Utc>) -> Result<u64, StoreError> {
        let result = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
            .bind(to_ms(truncate(now)))
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;
        Ok(result.rows_affected())
    }

    async fn create_token(&self, token: ApiToken) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO api_tokens (id, name, token_hash, created_at, last_used_at) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(token.id.to_string())
        .bind(&token.name)
        .bind(token.token_hash.0.as_slice())
        .bind(to_ms(truncate(token.created_at)))
        .bind(token.last_used_at.map(|t| to_ms(truncate(t))))
        .execute(self.writer())
        .await
        .map_err(|e| map_unique(e, "token"))?;

        Ok(())
    }

    async fn find_token(&self, hash: &TokenHash) -> Result<Option<ApiToken>, StoreError> {
        let row = sqlx::query(
            "SELECT id, name, token_hash, created_at, last_used_at \
             FROM api_tokens WHERE token_hash = ?",
        )
        .bind(hash.0.as_slice())
        .fetch_optional(self.reader())
        .await
        .map_err(map_sqlx)?;

        row.as_ref().map(decode_token).transpose()
    }

    async fn list_tokens(&self) -> Result<Vec<ApiToken>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, name, token_hash, created_at, last_used_at \
             FROM api_tokens ORDER BY id ASC",
        )
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?;

        rows.iter().map(decode_token).collect()
    }

    async fn touch_token(&self, id: TokenId, at: DateTime<Utc>) -> Result<(), StoreError> {
        let result = sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?")
            .bind(to_ms(truncate(at)))
            .bind(id.to_string())
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;

        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("token", id));
        }
        Ok(())
    }

    async fn delete_token(&self, id: TokenId) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM api_tokens WHERE id = ?")
            .bind(id.to_string())
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;

        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("token", id));
        }
        Ok(())
    }
}
