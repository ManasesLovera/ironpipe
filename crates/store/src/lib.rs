//! SQLite implementation of the store traits.

mod auth;
mod config;
mod run;
mod suspension;
mod util;
mod workflow;

use std::path::{Path, PathBuf};
use std::time::Duration;

use ironpipe_core::store::StoreError;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};
use sqlx::{Sqlite, Transaction};
use uuid::Uuid;

use crate::util::map_sqlx;

/// Highest database schema version understood by this build.
pub const SCHEMA_VERSION: u32 = 1;

/// How long SQLite waits for a lock before returning busy.
pub const DEFAULT_BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Number of pooled read connections opened alongside the single writer.
pub const DEFAULT_READ_CONNECTIONS: u32 = 4;

/// Embedded SQLite migrations.
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// SQLite-backed implementation of every [`ironpipe_core::store`] trait.
///
/// Writes go through a single pooled connection (`max_connections = 1`) using
/// `BEGIN IMMEDIATE` transactions in WAL mode, avoiding SQLite write-lock
/// contention under concurrency. Reads run concurrently on a separate read-only
/// pool.
#[derive(Clone, Debug)]
pub struct SqliteStore {
    writer: SqlitePool,
    reader: SqlitePool,
    path: PathBuf,
}

impl SqliteStore {
    /// Opens or creates the SQLite database at `path`, applies pending
    /// migrations, and refuses databases created by a newer schema version.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Backend`] if the directory cannot be created, the
    /// database cannot be opened, the database is from a newer app version, or
    /// migrations fail.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|io| StoreError::Backend(format!("I/O error ({:?})", io.kind())))?;
        }

        let writer_opts = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(DEFAULT_BUSY_TIMEOUT)
            .foreign_keys(true);

        let writer = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .connect_with(writer_opts)
            .await
            .map_err(map_sqlx)?;

        if let Err(err) = check_and_migrate(&writer).await {
            writer.close().await;
            return Err(err);
        }

        let reader_opts = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(false)
            .read_only(true)
            .busy_timeout(DEFAULT_BUSY_TIMEOUT)
            .foreign_keys(true);

        let reader = SqlitePoolOptions::new()
            .max_connections(DEFAULT_READ_CONNECTIONS)
            .connect_with(reader_opts)
            .await
            .map_err(map_sqlx)?;

        Ok(Self {
            writer,
            reader,
            path,
        })
    }

    /// Creates a consistent, standalone online backup of the database at `dest`
    /// while concurrent reads and writes continue in WAL mode.
    ///
    /// The snapshot is written to a sibling temporary file via `VACUUM INTO`
    /// and renamed into place once complete.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Backend`] if the snapshot or rename fails.
    pub async fn backup(&self, dest: impl AsRef<Path>) -> Result<(), StoreError> {
        let dest = dest.as_ref();
        let temp_name = format!(".ironpipe-backup-{}.tmp", Uuid::now_v7());
        let temp_path = dest.with_file_name(temp_name);
        let temp_str = temp_path
            .to_str()
            .ok_or_else(|| StoreError::Backend("backup path is not valid UTF-8".into()))?;

        // Open a dedicated connection so `VACUUM INTO` takes a consistent WAL
        // read snapshot without blocking the main writer pool.
        let opts = SqliteConnectOptions::new()
            .filename(&self.path)
            .create_if_missing(false)
            .busy_timeout(DEFAULT_BUSY_TIMEOUT)
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .map_err(map_sqlx)?;

        let result = sqlx::query("VACUUM INTO ?")
            .bind(temp_str)
            .execute(&pool)
            .await
            .map_err(map_sqlx);

        pool.close().await;

        if let Err(err) = result {
            let _ = std::fs::remove_file(&temp_path);
            return Err(err);
        }

        if let Err(io) = std::fs::rename(&temp_path, dest) {
            let _ = std::fs::remove_file(&temp_path);
            return Err(StoreError::Backend(format!("I/O error ({:?})", io.kind())));
        }

        Ok(())
    }

    /// Closes the writer and reader connection pools.
    pub async fn close(&self) {
        self.reader.close().await;
        self.writer.close().await;
    }

    /// Returns the filesystem path of the SQLite database.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Begins an immediate write transaction on the single writer connection.
    pub(crate) async fn begin_write(&self) -> Result<Transaction<'_, Sqlite>, StoreError> {
        self.writer
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(map_sqlx)
    }

    /// Returns the read pool for concurrent queries.
    pub(crate) fn reader(&self) -> &SqlitePool {
        &self.reader
    }

    /// Returns the single writer pool for single-statement writes.
    pub(crate) fn writer(&self) -> &SqlitePool {
        &self.writer
    }
}

async fn check_and_migrate(writer: &SqlitePool) -> Result<(), StoreError> {
    let user_version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(writer)
        .await
        .map_err(map_sqlx)?;

    if user_version > i64::from(SCHEMA_VERSION) {
        return Err(StoreError::Backend(
            "the database was created by a newer version of ironpipe".into(),
        ));
    }

    let has_migrations: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations')",
    )
    .fetch_one(writer)
    .await
    .map_err(map_sqlx)?;

    if has_migrations {
        let max_applied: Option<i64> =
            sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
                .fetch_one(writer)
                .await
                .map_err(map_sqlx)?;
        let max_known = MIGRATOR.iter().map(|m| m.version).max().unwrap_or(0);
        if max_applied.is_some_and(|v| v > max_known) {
            return Err(StoreError::Backend(
                "the database was created by a newer version of ironpipe".into(),
            ));
        }
    }

    MIGRATOR.run(writer).await.map_err(|err| match err {
        sqlx::migrate::MigrateError::Execute(sqlx_err) => map_sqlx(sqlx_err),
        sqlx::migrate::MigrateError::Source(_) => {
            StoreError::Backend("failed to load database migrations".into())
        }
        _ => StoreError::Backend("database migration failed".into()),
    })?;

    if user_version < i64::from(SCHEMA_VERSION) {
        sqlx::query("PRAGMA user_version = 1")
            .execute(writer)
            .await
            .map_err(map_sqlx)?;
    }

    Ok(())
}
