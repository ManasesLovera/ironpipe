//! SQLite implementation of the store traits.

mod agent;
mod auth;
mod config;
mod run;
mod suspension;
mod util;
mod workflow;

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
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
        Self::open_with_migrator(path, &MIGRATOR).await
    }

    async fn open_with_migrator(
        path: impl AsRef<Path>,
        migrator: &Migrator,
    ) -> Result<Self, StoreError> {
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

        if let Err(err) = check_and_migrate(&writer, &path, migrator).await {
            writer.close().await;
            return Err(err);
        }

        let reader_opts = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(false)
            .read_only(true)
            .busy_timeout(DEFAULT_BUSY_TIMEOUT)
            .foreign_keys(true);

        let reader = match SqlitePoolOptions::new()
            .max_connections(DEFAULT_READ_CONNECTIONS)
            .connect_with(reader_opts)
            .await
        {
            Ok(reader) => reader,
            Err(err) => {
                writer.close().await;
                return Err(map_sqlx(err));
            }
        };

        Ok(Self {
            writer,
            reader,
            path,
        })
    }

    /// Opens an existing database without running migrations or allowing writes.
    ///
    /// Used by health checks and backup validation so inspecting a database never
    /// changes it. Reads work normally; write methods fail with a storage error.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::NotFound`] if the file does not exist, or a storage error
    /// if it cannot be opened read-only.
    pub async fn open_read_only(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        require_existing_file(&path)?;

        let connect_options = || {
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(false)
                .read_only(true)
                .busy_timeout(DEFAULT_BUSY_TIMEOUT)
                .foreign_keys(true)
        };

        let writer = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .connect_with(connect_options())
            .await
            .map_err(map_sqlx)?;

        let reader = match SqlitePoolOptions::new()
            .max_connections(DEFAULT_READ_CONNECTIONS)
            .connect_with(connect_options())
            .await
        {
            Ok(reader) => reader,
            Err(err) => {
                writer.close().await;
                return Err(map_sqlx(err));
            }
        };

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
        backup_database(&self.path, dest).await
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

/// Creates a consistent, standalone online snapshot of the database at `path` at
/// `dest` using `VACUUM INTO`, without running migrations or writing to the source.
///
/// The snapshot is written through a read-only connection to a sibling temporary file
/// and renamed into place once complete, so concurrent reads and writes in WAL mode
/// continue and a failed backup leaves no partial file at `dest`.
///
/// # Errors
///
/// Returns [`StoreError::NotFound`] if the source database does not exist, or
/// [`StoreError::Backend`] if the snapshot or rename fails.
pub async fn backup_database(
    path: impl AsRef<Path>,
    dest: impl AsRef<Path>,
) -> Result<(), StoreError> {
    let path = path.as_ref();
    let dest = dest.as_ref();
    require_existing_file(path)?;

    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|io| StoreError::Backend(format!("I/O error ({:?})", io.kind())))?;
    }

    let temp_name = format!(".ironpipe-backup-{}.tmp", Uuid::now_v7());
    let temp_path = dest.with_file_name(temp_name);
    let temp_str = temp_path
        .to_str()
        .ok_or_else(|| StoreError::Backend("backup path is not valid UTF-8".into()))?;

    // Open a dedicated read-only connection so `VACUUM INTO` takes a consistent WAL
    // read snapshot without blocking the writer pool or modifying the source.
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .read_only(true)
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

    if let Err(io) = restrict_file(&temp_path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(StoreError::Backend(format!("I/O error ({:?})", io.kind())));
    }

    if let Err(io) = std::fs::rename(&temp_path, dest) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(StoreError::Backend(format!("I/O error ({:?})", io.kind())));
    }

    Ok(())
}

/// The result of reading a database file without changing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseHealth {
    /// Rows returned by `PRAGMA integrity_check`. Healthy databases report `["ok"]`.
    pub integrity: Vec<String>,
    /// The value of `PRAGMA user_version`.
    pub user_version: i64,
    /// Highest applied migration version, when the migrations table exists.
    pub applied_migration: Option<i64>,
    /// Highest migration version known to this build.
    pub latest_migration: i64,
    /// Whether the database has an applied ironpipe migration.
    pub has_schema: bool,
    /// Whether the database stores an encryption key check value.
    pub key_check_present: bool,
    /// Size of the database file in bytes.
    pub size_bytes: u64,
}

impl DatabaseHealth {
    /// Whether the integrity check reported no problems.
    #[must_use]
    pub fn integrity_ok(&self) -> bool {
        !self.integrity.is_empty() && self.integrity.iter().all(|line| line == "ok")
    }

    /// How many known migrations have not been applied yet.
    #[must_use]
    pub fn pending_migrations(&self) -> u64 {
        let applied = self.applied_migration.unwrap_or(0);
        u64::try_from(self.latest_migration.saturating_sub(applied)).unwrap_or(0)
    }

    /// Whether the database was created by a newer version of ironpipe.
    #[must_use]
    pub fn from_newer_version(&self) -> bool {
        self.user_version > i64::from(SCHEMA_VERSION)
            || self
                .applied_migration
                .is_some_and(|applied| applied > self.latest_migration)
    }
}

/// Reads integrity, schema version, migration state, and key check presence from a
/// database file over a read-only connection. The file is never created or changed.
///
/// # Errors
///
/// Returns [`StoreError::NotFound`] if the file does not exist, or a storage error if
/// the file is not a readable SQLite database.
pub async fn inspect_database(path: impl AsRef<Path>) -> Result<DatabaseHealth, StoreError> {
    let path = path.as_ref();
    require_existing_file(path)?;
    let size_bytes = std::fs::metadata(path)
        .map_err(|io| StoreError::Backend(format!("I/O error ({:?})", io.kind())))?
        .len();

    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .read_only(true)
        .busy_timeout(DEFAULT_BUSY_TIMEOUT);

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .map_err(map_sqlx)?;

    let result = read_health(&pool).await;
    pool.close().await;
    result.map(|health| DatabaseHealth {
        size_bytes,
        ..health
    })
}

async fn read_health(pool: &SqlitePool) -> Result<DatabaseHealth, StoreError> {
    let integrity: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(pool)
        .await
        .map_err(map_sqlx)?;

    let user_version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(pool)
        .await
        .map_err(map_sqlx)?;

    let has_migrations: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations')",
    )
    .fetch_one(pool)
    .await
    .map_err(map_sqlx)?;

    let applied_migration = if has_migrations {
        sqlx::query_scalar::<_, Option<i64>>("SELECT MAX(version) FROM _sqlx_migrations")
            .fetch_one(pool)
            .await
            .map_err(map_sqlx)?
    } else {
        None
    };

    let has_settings: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'settings')",
    )
    .fetch_one(pool)
    .await
    .map_err(map_sqlx)?;

    let key_check_present = if has_settings {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key = 'secrets_key_check')",
        )
        .fetch_one(pool)
        .await
        .map_err(map_sqlx)?
    } else {
        false
    };

    let latest_migration = MIGRATOR.iter().map(|m| m.version).max().unwrap_or(0);
    Ok(DatabaseHealth {
        integrity,
        user_version,
        applied_migration,
        latest_migration,
        has_schema: applied_migration.is_some_and(|version| version > 0),
        key_check_present,
        size_bytes: 0,
    })
}

fn require_existing_file(path: &Path) -> Result<(), StoreError> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(StoreError::Backend(format!(
            "{} is not a regular file",
            path.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(StoreError::not_found("database", path.display()))
        }
        Err(error) => Err(StoreError::Backend(format!(
            "I/O error ({:?})",
            error.kind()
        ))),
    }
}

/// Number of pre-migration backups kept beside the database.
const PRE_MIGRATION_BACKUPS_KEPT: usize = 5;
/// Prefix of pre-migration backup file names.
const PRE_MIGRATION_PREFIX: &str = "pre-migration-";

async fn check_and_migrate(
    writer: &SqlitePool,
    path: &Path,
    migrator: &Migrator,
) -> Result<(), StoreError> {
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

    let applied = if has_migrations {
        sqlx::query_scalar::<_, Option<i64>>("SELECT MAX(version) FROM _sqlx_migrations")
            .fetch_one(writer)
            .await
            .map_err(map_sqlx)?
    } else {
        None
    };
    let max_known = migrator.iter().map(|m| m.version).max().unwrap_or(0);
    if applied.is_some_and(|version| version > max_known) {
        return Err(StoreError::Backend(
            "the database was created by a newer version of ironpipe".into(),
        ));
    }

    let has_user_tables: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%')",
    )
    .fetch_one(writer)
    .await
    .map_err(map_sqlx)?;

    let applied_version = applied.unwrap_or(0);
    if max_known > 0 && applied_version < max_known && (applied.is_some() || has_user_tables) {
        let backup = backup_before_migration(path, applied_version, max_known).await?;
        tracing::info!(
            backup = %backup.display(),
            from_version = applied_version,
            to_version = max_known,
            "backed up the database before migrating"
        );
    }

    migrator.run(writer).await.map_err(|err| match err {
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

async fn backup_before_migration(
    db_path: &Path,
    from_version: i64,
    to_version: i64,
) -> Result<PathBuf, StoreError> {
    let dir = db_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join("backups");
    std::fs::create_dir_all(&dir)
        .map_err(|io| StoreError::Backend(format!("I/O error ({:?})", io.kind())))?;
    restrict_dir(&dir).map_err(|io| StoreError::Backend(format!("I/O error ({:?})", io.kind())))?;

    let stamp = Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
    let name = format!(
        "{PRE_MIGRATION_PREFIX}v{from_version}-to-v{to_version}-{stamp}-{}.db",
        Uuid::now_v7().simple()
    );
    let dest = dir.join(name);
    backup_database(db_path, &dest).await?;
    prune_pre_migration_backups(&dir);
    Ok(dest)
}

fn prune_pre_migration_backups(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            (name.starts_with(PRE_MIGRATION_PREFIX) && name.ends_with(".db")).then_some(name)
        })
        .collect();
    names.sort_by(|left, right| right.cmp(left));
    for old in names.into_iter().skip(PRE_MIGRATION_BACKUPS_KEPT) {
        let path = dir.join(old);
        if let Err(error) = std::fs::remove_file(&path) {
            tracing::warn!(
                path = %path.display(),
                %error,
                "could not remove an old pre-migration backup"
            );
        }
    }
}

fn restrict_file(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn restrict_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use ironpipe_core::store::VariableStore;
    use serde_json::json;

    use super::*;

    fn latest_version() -> i64 {
        MIGRATOR.iter().map(|m| m.version).max().unwrap()
    }

    async fn create_old_database_with_notes(path: &Path) {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE notes (body TEXT NOT NULL)",
            "CREATE TABLE _sqlx_migrations (\
                 version BIGINT PRIMARY KEY, \
                 description TEXT NOT NULL, \
                 installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP, \
                 success BOOLEAN NOT NULL, \
                 checksum BLOB NOT NULL, \
                 execution_time BIGINT NOT NULL\
             )",
            "INSERT INTO notes (body) VALUES ('keep me across the migration')",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        pool.close().await;
    }

    async fn read_note(path: &Path) -> String {
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(false)
            .read_only(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        let note: String = sqlx::query_scalar("SELECT body FROM notes LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        pool.close().await;
        note
    }

    fn pre_migration_files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.starts_with(PRE_MIGRATION_PREFIX))
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn opening_a_database_with_pending_migrations_backs_it_up_first() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("ironpipe.db");
        create_old_database_with_notes(&db).await;
        let backups = dir.path().join("backups");
        assert!(!backups.exists());

        let store = SqliteStore::open(&db).await.unwrap();
        let variables = store.list_variables().await.unwrap();
        assert!(variables.is_empty());
        store.close().await;

        // The migration ran and kept the pre-existing table.
        assert_eq!(read_note(&db).await, "keep me across the migration");

        // A consistent backup of the pre-migration data exists beside the database.
        let files = pre_migration_files(&backups);
        assert_eq!(files.len(), 1, "{files:?}");
        let expected = format!("pre-migration-v0-to-v{}-", latest_version());
        assert!(files[0].starts_with(&expected), "{files:?}");
        assert!(files[0].ends_with(".db"));
        let backup = backups.join(&files[0]);
        assert_eq!(read_note(&backup).await, "keep me across the migration");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let dir_mode = std::fs::metadata(&backups).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            let file_mode = std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600);
        }

        // Reopening an up-to-date database does not create another backup.
        let reopened = SqliteStore::open(&db).await.unwrap();
        reopened.close().await;
        assert_eq!(pre_migration_files(&backups).len(), 1);

        // A fresh database creates no pre-migration backup.
        let fresh_dir = tempfile::tempdir().unwrap();
        let fresh = fresh_dir.path().join("ironpipe.db");
        let store = SqliteStore::open(&fresh).await.unwrap();
        store.close().await;
        assert!(!fresh_dir.path().join("backups").exists());
    }

    #[tokio::test]
    async fn pre_migration_backups_are_pruned_to_the_newest_five() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..7 {
            let name = format!("{PRE_MIGRATION_PREFIX}2026010{index}T000000.000Z.db");
            std::fs::write(dir.path().join(name), b"snapshot").unwrap();
        }
        std::fs::write(dir.path().join("unrelated.db"), b"keep").unwrap();
        prune_pre_migration_backups(dir.path());
        let files = pre_migration_files(dir.path());
        assert_eq!(files.len(), PRE_MIGRATION_BACKUPS_KEPT);
        assert!(!files.iter().any(|name| name.contains("20260100T")));
        assert!(!files.iter().any(|name| name.contains("20260101T")));
        assert!(dir.path().join("unrelated.db").exists());
    }

    #[tokio::test]
    async fn backup_database_snapshots_without_changing_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("ironpipe.db");
        let store = SqliteStore::open(&db).await.unwrap();
        store
            .set_variable("greeting", json!("hello"))
            .await
            .unwrap();

        let dest = dir.path().join("snapshot.db");
        backup_database(&db, &dest).await.unwrap();
        let health = inspect_database(&dest).await.unwrap();
        assert!(health.integrity_ok());
        assert!(health.has_schema);
        assert_eq!(health.applied_migration, Some(latest_version()));
        assert_eq!(health.latest_migration, latest_version());
        assert!(!health.from_newer_version());
        assert_eq!(health.pending_migrations(), 0);

        let opened = SqliteStore::open_read_only(&dest).await.unwrap();
        let variables = opened.list_variables().await.unwrap();
        assert_eq!(variables.get("greeting"), Some(&json!("hello")));
        opened.close().await;
        store.close().await;

        // A missing source is reported as not found and leaves no snapshot.
        let missing = dir.path().join("missing.db");
        let error = backup_database(&missing, &dir.path().join("none.db"))
            .await
            .unwrap_err();
        assert!(
            matches!(
                error,
                StoreError::NotFound {
                    entity: "database",
                    ..
                }
            ),
            "{error:?}"
        );
        assert!(!dir.path().join("none.db").exists());
    }

    #[tokio::test]
    async fn open_read_only_reads_and_never_writes() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("ironpipe.db");
        let store = SqliteStore::open(&db).await.unwrap();
        store
            .set_variable("greeting", json!("hello"))
            .await
            .unwrap();
        store.close().await;

        let read_only = SqliteStore::open_read_only(&db).await.unwrap();
        let variables = read_only.list_variables().await.unwrap();
        assert_eq!(variables.get("greeting"), Some(&json!("hello")));
        let write = read_only.set_variable("greeting", json!("changed")).await;
        assert!(write.is_err(), "a read-only store must reject writes");
        read_only.close().await;

        let settings = SqliteStore::open(&db).await.unwrap();
        let variables = settings.list_variables().await.unwrap();
        assert_eq!(variables.get("greeting"), Some(&json!("hello")));
        settings.close().await;

        let error = SqliteStore::open_read_only(dir.path().join("missing.db"))
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            StoreError::NotFound {
                entity: "database",
                ..
            }
        ));
        assert!(!dir.path().join("missing.db").exists());
    }

    #[tokio::test]
    async fn inspect_reports_a_bad_file_without_changing_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("junk.db");
        std::fs::write(&path, b"not a sqlite database").unwrap();
        let before = std::fs::read(&path).unwrap();
        let error = inspect_database(&path).await.unwrap_err();
        assert!(matches!(error, StoreError::Backend(_)), "{error:?}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}
