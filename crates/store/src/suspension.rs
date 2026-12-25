//! `SuspensionStore` implementation for SQLite.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use ironpipe_core::store::{
    ClaimKey, ClaimOutcome, StepRecord, StoreError, Suspension, SuspensionStore,
};
use ironpipe_core::{RunId, RunStatus};
use sqlx::sqlite::SqliteRow;

use crate::SqliteStore;
use crate::run::save_step_tx;
use crate::util::{
    from_json, from_ms, from_ms_opt, int, int_opt, is_foreign_key, is_unique, map_sqlx, parse_enum,
    parse_id, parse_suspend_kind, suspend_kind_text, text, text_opt, to_json, to_ms,
    token_hash_opt, truncate,
};

fn decode_suspension(row: &SqliteRow) -> Result<Suspension, StoreError> {
    let resume_data = text_opt(row, "resume_data")?
        .map(|s| from_json(&s))
        .transpose()?;
    Ok(Suspension {
        id: parse_id(&text(row, "id")?)?,
        run_id: parse_id(&text(row, "run_id")?)?,
        node_id: text(row, "node_id")?,
        kind: parse_suspend_kind(&text(row, "kind")?)?,
        token_hash: token_hash_opt(row, "token_hash")?,
        wake_at: from_ms_opt(int_opt(row, "wake_at")?)?,
        page: from_json(&text(row, "page")?)?,
        child_run_ids: from_json(&text(row, "child_run_ids")?)?,
        created_at: from_ms(int(row, "created_at")?)?,
        claimed_at: from_ms_opt(int_opt(row, "claimed_at")?)?,
        resume_data,
        cancelled_at: from_ms_opt(int_opt(row, "cancelled_at")?)?,
    })
}

#[async_trait]
impl SuspensionStore for SqliteStore {
    async fn create_suspension(
        &self,
        suspension: Suspension,
        step: StepRecord,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;

        let status: Option<String> = sqlx::query_scalar("SELECT status FROM runs WHERE id = ?")
            .bind(suspension.run_id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx)?;

        let status = status.ok_or_else(|| StoreError::not_found("run", suspension.run_id))?;
        let parsed: RunStatus = parse_enum(&status, "run status")?;
        if parsed.is_terminal() {
            return Err(StoreError::Conflict("the run has already ended"));
        }

        let page_json = to_json(&suspension.page)?;
        let child_ids_json = to_json(&suspension.child_run_ids)?;
        let resume_json = suspension.resume_data.as_ref().map(to_json).transpose()?;
        let wake_ms = suspension.wake_at.map(|t| to_ms(truncate(t)));
        let created_ms = to_ms(truncate(suspension.created_at));
        let claimed_ms = suspension.claimed_at.map(|t| to_ms(truncate(t)));
        let cancelled_ms = suspension.cancelled_at.map(|t| to_ms(truncate(t)));

        let res = sqlx::query(
            "INSERT INTO suspensions ( \
                 id, run_id, node_id, kind, token_hash, wake_at, page, child_run_ids, \
                 created_at, claimed_at, resume_data, cancelled_at \
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(suspension.id.to_string())
        .bind(suspension.run_id.to_string())
        .bind(&suspension.node_id)
        .bind(suspend_kind_text(suspension.kind))
        .bind(suspension.token_hash.as_ref().map(|h| h.0.as_slice()))
        .bind(wake_ms)
        .bind(&page_json)
        .bind(&child_ids_json)
        .bind(created_ms)
        .bind(claimed_ms)
        .bind(resume_json.as_deref())
        .bind(cancelled_ms)
        .execute(&mut *tx)
        .await;

        match res {
            Ok(_) => {}
            Err(err) if is_foreign_key(&err) => {
                return Err(StoreError::not_found("run", suspension.run_id));
            }
            Err(err) if is_unique(&err) => {
                return Err(StoreError::AlreadyExists("suspension"));
            }
            Err(err) => return Err(map_sqlx(err)),
        }

        for child_id in &suspension.child_run_ids {
            sqlx::query(
                "INSERT OR IGNORE INTO suspension_children (suspension_id, child_run_id) \
                 VALUES (?, ?)",
            )
            .bind(suspension.id.to_string())
            .bind(child_id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx)?;
        }

        save_step_tx(&mut tx, suspension.run_id, step).await?;
        tx.commit().await.map_err(map_sqlx)?;
        Ok(())
    }

    async fn find_suspension(&self, key: &ClaimKey) -> Result<Option<Suspension>, StoreError> {
        let row = match key {
            ClaimKey::Id(id) => sqlx::query(
                "SELECT id, run_id, node_id, kind, token_hash, wake_at, page, \
                     child_run_ids, created_at, claimed_at, resume_data, cancelled_at \
                     FROM suspensions WHERE id = ?",
            )
            .bind(id.to_string())
            .fetch_optional(self.reader())
            .await
            .map_err(map_sqlx)?,
            ClaimKey::Token(hash) => sqlx::query(
                "SELECT id, run_id, node_id, kind, token_hash, wake_at, page, \
                     child_run_ids, created_at, claimed_at, resume_data, cancelled_at \
                     FROM suspensions WHERE token_hash = ?",
            )
            .bind(hash.0.as_slice())
            .fetch_optional(self.reader())
            .await
            .map_err(map_sqlx)?,
        };

        row.as_ref().map(decode_suspension).transpose()
    }

    async fn claim(
        &self,
        key: &ClaimKey,
        data: ironpipe_core::ResumeData,
        at: DateTime<Utc>,
    ) -> Result<ClaimOutcome, StoreError> {
        let mut tx = self.begin_write().await?;
        let at_ms = to_ms(truncate(at));
        let data_json = to_json(&data)?;

        let updated = match key {
            ClaimKey::Id(id) => sqlx::query(
                "UPDATE suspensions SET claimed_at = ?, resume_data = ? \
                     WHERE id = ? AND claimed_at IS NULL AND cancelled_at IS NULL \
                     RETURNING id, run_id, node_id, kind, token_hash, wake_at, page, \
                     child_run_ids, created_at, claimed_at, resume_data, cancelled_at",
            )
            .bind(at_ms)
            .bind(&data_json)
            .bind(id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx)?,
            ClaimKey::Token(hash) => sqlx::query(
                "UPDATE suspensions SET claimed_at = ?, resume_data = ? \
                     WHERE token_hash = ? AND claimed_at IS NULL AND cancelled_at IS NULL \
                     RETURNING id, run_id, node_id, kind, token_hash, wake_at, page, \
                     child_run_ids, created_at, claimed_at, resume_data, cancelled_at",
            )
            .bind(at_ms)
            .bind(&data_json)
            .bind(hash.0.as_slice())
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx)?,
        };

        if let Some(row) = updated {
            let suspension = decode_suspension(&row)?;
            tx.commit().await.map_err(map_sqlx)?;
            return Ok(ClaimOutcome::Claimed(Box::new(suspension)));
        }

        // Row was not claimable; inspect its state.
        let existing = match key {
            ClaimKey::Id(id) => {
                sqlx::query("SELECT claimed_at, cancelled_at FROM suspensions WHERE id = ?")
                    .bind(id.to_string())
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(map_sqlx)?
            }
            ClaimKey::Token(hash) => {
                sqlx::query("SELECT claimed_at, cancelled_at FROM suspensions WHERE token_hash = ?")
                    .bind(hash.0.as_slice())
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(map_sqlx)?
            }
        };

        let outcome = match existing {
            None => ClaimOutcome::NotFound,
            Some(row) if int_opt(&row, "claimed_at")?.is_some() => ClaimOutcome::AlreadyClaimed,
            Some(row) if int_opt(&row, "cancelled_at")?.is_some() => ClaimOutcome::Cancelled,
            Some(_) => ClaimOutcome::AlreadyClaimed,
        };
        Ok(outcome)
    }

    async fn list_suspensions(&self, run: RunId) -> Result<Vec<Suspension>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, run_id, node_id, kind, token_hash, wake_at, page, \
             child_run_ids, created_at, claimed_at, resume_data, cancelled_at \
             FROM suspensions WHERE run_id = ? ORDER BY created_at ASC, id ASC",
        )
        .bind(run.to_string())
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?;

        rows.iter().map(decode_suspension).collect()
    }

    async fn find_by_child(&self, child: RunId) -> Result<Vec<Suspension>, StoreError> {
        let rows = sqlx::query(
            "SELECT s.id, s.run_id, s.node_id, s.kind, s.token_hash, s.wake_at, s.page, \
                    s.child_run_ids, s.created_at, s.claimed_at, s.resume_data, s.cancelled_at \
             FROM suspension_children c \
             JOIN suspensions s ON s.id = c.suspension_id \
             WHERE c.child_run_id = ? AND s.claimed_at IS NULL AND s.cancelled_at IS NULL \
             ORDER BY s.created_at ASC, s.id ASC",
        )
        .bind(child.to_string())
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?;

        rows.iter().map(decode_suspension).collect()
    }

    async fn list_due(
        &self,
        now: DateTime<Utc>,
        limit: u32,
    ) -> Result<Vec<Suspension>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, run_id, node_id, kind, token_hash, wake_at, page, \
             child_run_ids, created_at, claimed_at, resume_data, cancelled_at \
             FROM suspensions \
             WHERE wake_at IS NOT NULL AND wake_at <= ? \
               AND claimed_at IS NULL AND cancelled_at IS NULL \
             ORDER BY wake_at ASC, id ASC \
             LIMIT ?",
        )
        .bind(to_ms(truncate(now)))
        .bind(i64::from(limit))
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?;

        rows.iter().map(decode_suspension).collect()
    }

    async fn next_wake_at(&self) -> Result<Option<DateTime<Utc>>, StoreError> {
        let ms: Option<i64> = sqlx::query_scalar(
            "SELECT MIN(wake_at) FROM suspensions \
             WHERE wake_at IS NOT NULL AND claimed_at IS NULL AND cancelled_at IS NULL",
        )
        .fetch_one(self.reader())
        .await
        .map_err(map_sqlx)?;

        from_ms_opt(ms)
    }

    async fn claimed_pending(&self) -> Result<Vec<Suspension>, StoreError> {
        let rows = sqlx::query(
            "SELECT s.id, s.run_id, s.node_id, s.kind, s.token_hash, s.wake_at, s.page, \
                    s.child_run_ids, s.created_at, s.claimed_at, s.resume_data, s.cancelled_at \
             FROM suspensions s \
             JOIN runs r ON r.id = s.run_id \
             JOIN run_steps st ON st.run_id = s.run_id AND st.node_id = s.node_id \
             WHERE s.claimed_at IS NOT NULL \
               AND r.status NOT IN ('success', 'failed', 'cancelled') \
               AND st.status = 'waiting' \
             ORDER BY s.created_at ASC, s.id ASC",
        )
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?;

        rows.iter().map(decode_suspension).collect()
    }

    async fn cancel_suspensions(&self, run: RunId, at: DateTime<Utc>) -> Result<u64, StoreError> {
        let result = sqlx::query(
            "UPDATE suspensions SET cancelled_at = ? \
             WHERE run_id = ? AND claimed_at IS NULL AND cancelled_at IS NULL",
        )
        .bind(to_ms(truncate(at)))
        .bind(run.to_string())
        .execute(self.writer())
        .await
        .map_err(map_sqlx)?;

        Ok(result.rows_affected())
    }
}
