//! `CredentialStore`, `VariableStore`, `ChatStore`, `ScheduleStore`, and
//! `SettingsStore` implementations for SQLite.

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use ironpipe_core::store::{
    ChatMessage, ChatStore, CredentialMeta, CredentialStore, EncryptedBlob, NewRun, ScheduleStore,
    SettingsStore, StoreError, StoredCredential, VariableStore,
};
use ironpipe_core::{CredentialId, WorkflowId};
use serde_json::Value;
use sqlx::sqlite::SqliteRow;

use crate::SqliteStore;
use crate::run::insert_run_tx;
use crate::util::{
    blob, chat_role_text, from_json, from_ms, from_ms_opt, int, is_foreign_key, map_sqlx,
    map_unique, parse_chat_role, parse_id, text, to_json, to_ms, truncate,
};

fn chat_message_id(created_at: DateTime<Utc>) -> String {
    let seconds = u64::try_from(created_at.timestamp()).unwrap_or(0);
    let subsec = created_at.timestamp_subsec_nanos();
    let timestamp = uuid::Timestamp::from_unix(uuid::ContextV7::new(), seconds, subsec);
    uuid::Uuid::new_v7(timestamp).to_string()
}

fn decode_credential_meta(row: &SqliteRow) -> Result<CredentialMeta, StoreError> {
    Ok(CredentialMeta {
        id: parse_id(&text(row, "id")?)?,
        name: text(row, "name")?,
        credential_type: text(row, "type")?,
        created_at: from_ms(int(row, "created_at")?)?,
        updated_at: from_ms(int(row, "updated_at")?)?,
    })
}

fn decode_credential(row: &SqliteRow) -> Result<StoredCredential, StoreError> {
    Ok(StoredCredential {
        meta: decode_credential_meta(row)?,
        blob: EncryptedBlob {
            nonce: blob(row, "nonce")?,
            ciphertext: blob(row, "ciphertext")?,
        },
    })
}

#[async_trait]
impl CredentialStore for SqliteStore {
    async fn create_credential(&self, credential: StoredCredential) -> Result<(), StoreError> {
        let created_ms = to_ms(truncate(credential.meta.created_at));
        let updated_ms = to_ms(truncate(credential.meta.updated_at));
        sqlx::query(
            "INSERT INTO credentials (id, name, type, nonce, ciphertext, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(credential.meta.id.to_string())
        .bind(&credential.meta.name)
        .bind(&credential.meta.credential_type)
        .bind(credential.blob.nonce.as_slice())
        .bind(credential.blob.ciphertext.as_slice())
        .bind(created_ms)
        .bind(updated_ms)
        .execute(self.writer())
        .await
        .map_err(|e| map_unique(e, "credential"))?;

        Ok(())
    }

    async fn get_credential(
        &self,
        id: CredentialId,
    ) -> Result<Option<StoredCredential>, StoreError> {
        let row = sqlx::query(
            "SELECT id, name, type, nonce, ciphertext, created_at, updated_at \
             FROM credentials WHERE id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(self.reader())
        .await
        .map_err(map_sqlx)?;

        row.as_ref().map(decode_credential).transpose()
    }

    async fn list_credentials(&self) -> Result<Vec<CredentialMeta>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, name, type, created_at, updated_at FROM credentials ORDER BY id ASC",
        )
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?;

        rows.iter().map(decode_credential_meta).collect()
    }

    async fn update_credential(&self, credential: StoredCredential) -> Result<(), StoreError> {
        let created_ms = to_ms(truncate(credential.meta.created_at));
        let updated_ms = to_ms(truncate(credential.meta.updated_at));
        let result = sqlx::query(
            "UPDATE credentials SET name = ?, type = ?, nonce = ?, ciphertext = ?, created_at = ?, updated_at = ? \
             WHERE id = ?",
        )
        .bind(&credential.meta.name)
        .bind(&credential.meta.credential_type)
        .bind(credential.blob.nonce.as_slice())
        .bind(credential.blob.ciphertext.as_slice())
        .bind(created_ms)
        .bind(updated_ms)
        .bind(credential.meta.id.to_string())
        .execute(self.writer())
        .await
        .map_err(map_sqlx)?;

        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("credential", credential.meta.id));
        }
        Ok(())
    }

    async fn replace_blobs(
        &self,
        blobs: Vec<(CredentialId, EncryptedBlob)>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        for (id, blob) in blobs {
            let result =
                sqlx::query("UPDATE credentials SET nonce = ?, ciphertext = ? WHERE id = ?")
                    .bind(blob.nonce.as_slice())
                    .bind(blob.ciphertext.as_slice())
                    .bind(id.to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(map_sqlx)?;
            if result.rows_affected() == 0 {
                return Err(StoreError::not_found("credential", id));
            }
        }
        tx.commit().await.map_err(map_sqlx)?;
        Ok(())
    }

    async fn delete_credential(&self, id: CredentialId) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM credentials WHERE id = ?")
            .bind(id.to_string())
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;
        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("credential", id));
        }
        Ok(())
    }
}

#[async_trait]
impl VariableStore for SqliteStore {
    async fn list_variables(&self) -> Result<BTreeMap<String, Value>, StoreError> {
        let rows = sqlx::query("SELECT key, value FROM variables ORDER BY key ASC")
            .fetch_all(self.reader())
            .await
            .map_err(map_sqlx)?;

        let mut map = BTreeMap::new();
        for row in &rows {
            map.insert(text(row, "key")?, from_json(&text(row, "value")?)?);
        }
        Ok(map)
    }

    async fn get_variable(&self, key: &str) -> Result<Option<Value>, StoreError> {
        let val: Option<String> = sqlx::query_scalar("SELECT value FROM variables WHERE key = ?")
            .bind(key)
            .fetch_optional(self.reader())
            .await
            .map_err(map_sqlx)?;

        val.as_deref().map(from_json).transpose()
    }

    async fn set_variable(&self, key: &str, value: Value) -> Result<(), StoreError> {
        let value_json = to_json(&value)?;
        sqlx::query(
            "INSERT INTO variables (key, value) VALUES (?, ?) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(&value_json)
        .execute(self.writer())
        .await
        .map_err(map_sqlx)?;
        Ok(())
    }

    async fn delete_variable(&self, key: &str) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM variables WHERE key = ?")
            .bind(key)
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;
        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("variable", key));
        }
        Ok(())
    }

    async fn replace_variables(
        &self,
        variables: BTreeMap<String, Value>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        sqlx::query("DELETE FROM variables")
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx)?;

        for (key, value) in variables {
            let value_json = to_json(&value)?;
            sqlx::query("INSERT INTO variables (key, value) VALUES (?, ?)")
                .bind(key)
                .bind(&value_json)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx)?;
        }

        tx.commit().await.map_err(map_sqlx)?;
        Ok(())
    }
}

#[async_trait]
impl ChatStore for SqliteStore {
    async fn append_messages(
        &self,
        workflow: WorkflowId,
        session: &str,
        messages: Vec<ChatMessage>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        for message in messages {
            let created = truncate(message.created_at);
            let id = chat_message_id(created);
            let res = sqlx::query(
                "INSERT INTO chat_messages (id, workflow_id, session_id, role, content, created_at) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(workflow.to_string())
            .bind(session)
            .bind(chat_role_text(message.role))
            .bind(&message.content)
            .bind(to_ms(created))
            .execute(&mut *tx)
            .await;

            match res {
                Ok(_) => {}
                Err(err) if is_foreign_key(&err) => {
                    return Err(StoreError::not_found("workflow", workflow));
                }
                Err(err) => return Err(map_sqlx(err)),
            }
        }
        tx.commit().await.map_err(map_sqlx)?;
        Ok(())
    }

    async fn last_messages(
        &self,
        workflow: WorkflowId,
        session: &str,
        limit: u32,
    ) -> Result<Vec<ChatMessage>, StoreError> {
        let mut rows = sqlx::query(
            "SELECT role, content, created_at FROM chat_messages \
             WHERE workflow_id = ? AND session_id = ? \
             ORDER BY rowid DESC LIMIT ?",
        )
        .bind(workflow.to_string())
        .bind(session)
        .bind(i64::from(limit))
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?;

        rows.reverse();
        rows.iter()
            .map(|row| {
                Ok(ChatMessage {
                    role: parse_chat_role(&text(row, "role")?)?,
                    content: text(row, "content")?,
                    created_at: from_ms(int(row, "created_at")?)?,
                })
            })
            .collect()
    }
}

#[async_trait]
impl ScheduleStore for SqliteStore {
    async fn last_fired(
        &self,
        workflow: WorkflowId,
        node_id: &str,
    ) -> Result<Option<DateTime<Utc>>, StoreError> {
        let ms: Option<i64> = sqlx::query_scalar(
            "SELECT last_fired_at FROM schedule_state WHERE workflow_id = ? AND node_id = ?",
        )
        .bind(workflow.to_string())
        .bind(node_id)
        .fetch_optional(self.reader())
        .await
        .map_err(map_sqlx)?;

        from_ms_opt(ms)
    }

    async fn fire(
        &self,
        workflow: WorkflowId,
        node_id: &str,
        fired_at: DateTime<Utc>,
        run: Option<NewRun>,
    ) -> Result<bool, StoreError> {
        let mut tx = self.begin_write().await?;
        let fired_ms = to_ms(truncate(fired_at));

        let last: Option<i64> = sqlx::query_scalar(
            "SELECT last_fired_at FROM schedule_state WHERE workflow_id = ? AND node_id = ?",
        )
        .bind(workflow.to_string())
        .bind(node_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx)?;

        if last.is_some_and(|t| t >= fired_ms) {
            return Ok(false);
        }

        if let Some(run) = run {
            insert_run_tx(&mut tx, run).await?;
        }

        let res = sqlx::query(
            "INSERT INTO schedule_state (workflow_id, node_id, last_fired_at) \
             VALUES (?, ?, ?) \
             ON CONFLICT (workflow_id, node_id) DO UPDATE SET last_fired_at = excluded.last_fired_at",
        )
        .bind(workflow.to_string())
        .bind(node_id)
        .bind(fired_ms)
        .execute(&mut *tx)
        .await;

        match res {
            Ok(_) => {}
            Err(err) if is_foreign_key(&err) => {
                return Err(StoreError::not_found("workflow", workflow));
            }
            Err(err) => return Err(map_sqlx(err)),
        }

        tx.commit().await.map_err(map_sqlx)?;
        Ok(true)
    }
}

#[async_trait]
impl SettingsStore for SqliteStore {
    async fn get_setting(&self, key: &str) -> Result<Option<Value>, StoreError> {
        let val: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(self.reader())
            .await
            .map_err(map_sqlx)?;

        val.as_deref().map(from_json).transpose()
    }

    async fn set_settings(&self, values: BTreeMap<String, Value>) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        for (key, value) in values {
            if value.is_null() {
                sqlx::query("DELETE FROM settings WHERE key = ?")
                    .bind(key)
                    .execute(&mut *tx)
                    .await
                    .map_err(map_sqlx)?;
            } else {
                let value_json = to_json(&value)?;
                sqlx::query(
                    "INSERT INTO settings (key, value) VALUES (?, ?) \
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                )
                .bind(key)
                .bind(&value_json)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx)?;
            }
        }
        tx.commit().await.map_err(map_sqlx)?;
        Ok(())
    }
}
