//! Conversions between database values and core types.
//!
//! Errors built here never include stored text: a corrupt row is reported by kind only,
//! because its content may be user data.

use std::str::FromStr;

use chrono::{DateTime, SubsecRound, Utc};
use ironpipe_core::SuspendKind;
use ironpipe_core::store::{ChatRole, StoreError, TokenHash, TriggerKind};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::Row;
use sqlx::error::ErrorKind;
use sqlx::sqlite::SqliteRow;

/// Maps a driver error to a storage error without stored values in the text.
pub(crate) fn map_sqlx(error: sqlx::Error) -> StoreError {
    let detail = match &error {
        sqlx::Error::Database(db) => match db.code() {
            Some(code) => format!("database error {code}"),
            None => "database error".to_owned(),
        },
        sqlx::Error::Io(io) => format!("I/O error ({:?})", io.kind()),
        sqlx::Error::PoolTimedOut => "the database is busy".to_owned(),
        sqlx::Error::PoolClosed => "the database is closed".to_owned(),
        sqlx::Error::RowNotFound => "a required row is missing".to_owned(),
        _ => "database operation failed".to_owned(),
    };
    StoreError::Backend(detail)
}

/// Whether the driver rejected a unique or primary key constraint.
pub(crate) fn is_unique(error: &sqlx::Error) -> bool {
    matches!(
        error,
        sqlx::Error::Database(db) if db.kind() == ErrorKind::UniqueViolation
    )
}

/// Whether the driver rejected a foreign key.
pub(crate) fn is_foreign_key(error: &sqlx::Error) -> bool {
    matches!(
        error,
        sqlx::Error::Database(db) if db.kind() == ErrorKind::ForeignKeyViolation
    )
}

/// Maps a unique violation to [`StoreError::AlreadyExists`].
pub(crate) fn map_unique(error: sqlx::Error, entity: &'static str) -> StoreError {
    if is_unique(&error) {
        StoreError::AlreadyExists(entity)
    } else {
        map_sqlx(error)
    }
}

/// A storage error for a row that does not fit its column.
pub(crate) fn invalid_data(what: &'static str) -> StoreError {
    StoreError::Backend(format!("the database contains an invalid {what}"))
}

pub(crate) fn to_ms(time: DateTime<Utc>) -> i64 {
    time.timestamp_millis()
}

pub(crate) fn truncate(time: DateTime<Utc>) -> DateTime<Utc> {
    time.trunc_subsecs(3)
}

pub(crate) fn from_ms(ms: i64) -> Result<DateTime<Utc>, StoreError> {
    DateTime::from_timestamp_millis(ms).ok_or_else(|| invalid_data("time"))
}

pub(crate) fn from_ms_opt(ms: Option<i64>) -> Result<Option<DateTime<Utc>>, StoreError> {
    ms.map(from_ms).transpose()
}

pub(crate) fn to_json<T: Serialize + ?Sized>(value: &T) -> Result<String, StoreError> {
    serde_json::to_string(value)
        .map_err(|_| StoreError::Backend("a value could not be encoded".into()))
}

pub(crate) fn from_json<T: DeserializeOwned>(text: &str) -> Result<T, StoreError> {
    serde_json::from_str(text)
        .map_err(|_| StoreError::Backend("a stored value could not be decoded".into()))
}

pub(crate) fn parse_id<T: FromStr>(text: &str) -> Result<T, StoreError> {
    text.parse().map_err(|_| invalid_data("identifier"))
}

pub(crate) fn parse_enum<T: FromStr>(text: &str, what: &'static str) -> Result<T, StoreError> {
    text.parse().map_err(|_| invalid_data(what))
}

pub(crate) fn text(row: &SqliteRow, column: &str) -> Result<String, StoreError> {
    row.try_get::<String, _>(column).map_err(map_sqlx)
}

pub(crate) fn text_opt(row: &SqliteRow, column: &str) -> Result<Option<String>, StoreError> {
    row.try_get::<Option<String>, _>(column).map_err(map_sqlx)
}

pub(crate) fn int(row: &SqliteRow, column: &str) -> Result<i64, StoreError> {
    row.try_get::<i64, _>(column).map_err(map_sqlx)
}

pub(crate) fn int_opt(row: &SqliteRow, column: &str) -> Result<Option<i64>, StoreError> {
    row.try_get::<Option<i64>, _>(column).map_err(map_sqlx)
}

pub(crate) fn blob(row: &SqliteRow, column: &str) -> Result<Vec<u8>, StoreError> {
    row.try_get::<Vec<u8>, _>(column).map_err(map_sqlx)
}

pub(crate) fn blob_opt(row: &SqliteRow, column: &str) -> Result<Option<Vec<u8>>, StoreError> {
    row.try_get::<Option<Vec<u8>>, _>(column).map_err(map_sqlx)
}

pub(crate) fn token_hash_opt(
    row: &SqliteRow,
    column: &str,
) -> Result<Option<TokenHash>, StoreError> {
    Ok(blob_opt(row, column)?.map(TokenHash))
}

pub(crate) fn trigger_kind_text(kind: TriggerKind) -> &'static str {
    match kind {
        TriggerKind::Manual => "manual",
        TriggerKind::Webhook => "webhook",
        TriggerKind::Schedule => "schedule",
        TriggerKind::Form => "form",
        TriggerKind::Chat => "chat",
        TriggerKind::Telegram => "telegram",
        TriggerKind::WorkflowCall => "workflow_call",
        TriggerKind::Error => "error",
    }
}

pub(crate) fn parse_trigger_kind(text: &str) -> Result<TriggerKind, StoreError> {
    Ok(match text {
        "manual" => TriggerKind::Manual,
        "webhook" => TriggerKind::Webhook,
        "schedule" => TriggerKind::Schedule,
        "form" => TriggerKind::Form,
        "chat" => TriggerKind::Chat,
        "telegram" => TriggerKind::Telegram,
        "workflow_call" => TriggerKind::WorkflowCall,
        "error" => TriggerKind::Error,
        _ => return Err(invalid_data("trigger kind")),
    })
}

pub(crate) fn suspend_kind_text(kind: SuspendKind) -> &'static str {
    match kind {
        SuspendKind::Timer => "timer",
        SuspendKind::Webhook => "webhook",
        SuspendKind::Form => "form",
        SuspendKind::Approval => "approval",
        SuspendKind::ChildRun => "child_run",
    }
}

pub(crate) fn parse_suspend_kind(text: &str) -> Result<SuspendKind, StoreError> {
    Ok(match text {
        "timer" => SuspendKind::Timer,
        "webhook" => SuspendKind::Webhook,
        "form" => SuspendKind::Form,
        "approval" => SuspendKind::Approval,
        "child_run" => SuspendKind::ChildRun,
        _ => return Err(invalid_data("suspension kind")),
    })
}

pub(crate) fn chat_role_text(role: ChatRole) -> &'static str {
    match role {
        ChatRole::System => "system",
        ChatRole::User => "user",
        ChatRole::Assistant => "assistant",
    }
}

pub(crate) fn parse_chat_role(text: &str) -> Result<ChatRole, StoreError> {
    Ok(match text {
        "system" => ChatRole::System,
        "user" => ChatRole::User,
        "assistant" => ChatRole::Assistant,
        _ => return Err(invalid_data("chat role")),
    })
}
