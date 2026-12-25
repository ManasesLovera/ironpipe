//! Online database backups and offline restores.
//!
//! A backup is a directory with `ironpipe.db` and, only when requested, the `key`
//! file. The database is copied through a consistent read snapshot while the
//! server keeps running. Restoring replaces the database of a stopped server; it
//! refuses to overwrite existing data unless the caller confirmed, checks the
//! backup before touching anything, and verifies that the backup's key (or the
//! target's key) matches the database.
//!
//! Nothing here logs or returns key material.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ironpipe_core::store::Store;
use ironpipe_store::{SqliteStore, backup_database, inspect_database};
use uuid::Uuid;

use super::{OpsError, create_private_dir, restrict_file};
use crate::config::{Config, DATABASE_FILE_NAME, KEY_FILE_NAME};
use crate::secrets::SecretService;

/// Warning shown when a backup includes the encryption key.
pub const INCLUDE_KEY_WARNING: &str = "Warning: this backup includes the encryption key. Anyone \
with the backup and key can decrypt its credentials. Store it with private permissions.";

/// What a backup wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupReport {
    /// The backup directory.
    pub destination: PathBuf,
    /// Path of the database snapshot inside the directory.
    pub database: PathBuf,
    /// Path of the copied key file, when included.
    pub key: Option<PathBuf>,
    /// Whether the backup includes the encryption key.
    pub key_included: bool,
    /// Size of the database snapshot in bytes.
    pub bytes: u64,
}

/// What a restore replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    /// The restored database path.
    pub database: PathBuf,
    /// Whether an existing database was replaced.
    pub replaced: bool,
    /// Whether a key file from the backup was written.
    pub key_restored: bool,
    /// Size of the restored database in bytes.
    pub bytes: u64,
}

/// Creates an online backup of `config`'s database in the empty directory `dest`.
///
/// The snapshot is consistent while the server keeps reading and writing. The key
/// is copied only when `include_key` is true; the caller should show
/// [`INCLUDE_KEY_WARNING`] when it is.
///
/// # Errors
///
/// Returns an error if the database is missing, the destination is not an empty
/// directory, including the key was requested but no key is available, or the
/// snapshot cannot be written.
pub async fn create_backup(
    config: &Config,
    dest: &Path,
    include_key: bool,
) -> Result<BackupReport, OpsError> {
    let source_db = config.db_path();
    if !source_db.is_file() {
        return Err(OpsError::Invalid(format!(
            "no database found at {}; start ironpipe once or check --data-dir",
            source_db.display()
        )));
    }

    // Read the key before touching the destination so a missing key leaves no
    // partial backup behind.
    let key_material = if include_key {
        Some(read_key_material(config)?)
    } else {
        None
    };

    prepare_destination(dest)?;
    let database = dest.join(DATABASE_FILE_NAME);

    backup_database(&source_db, &database).await?;
    if let Err(error) = restrict_file(&database) {
        let _ = std::fs::remove_file(&database);
        return Err(OpsError::io(&database, error));
    }

    let key = match key_material {
        Some(material) => {
            let key_path = dest.join(KEY_FILE_NAME);
            if let Err(error) = write_private_file(&key_path, &material) {
                let _ = std::fs::remove_file(&database);
                return Err(error);
            }
            Some(key_path)
        }
        None => None,
    };

    let bytes = std::fs::metadata(&database)
        .map_err(|error| OpsError::io(&database, error))?
        .len();
    tracing::info!(
        destination = %dest.display(),
        key_included = include_key,
        bytes,
        "backup written"
    );
    let key_included = key.is_some();
    Ok(BackupReport {
        destination: dest.to_path_buf(),
        database,
        key,
        key_included,
        bytes,
    })
}

/// Restores a backup into `config`'s data directory, which must be offline.
///
/// `source` is a backup directory, or a database file. When the target database
/// already exists, the restore fails unless `confirmed` is true; nothing is read
/// or written before that check passes. The backup is validated and its key match
/// checked on a private copy before the target is replaced. Stale WAL and shared
/// memory sidecars of the old database are removed.
///
/// # Errors
///
/// Returns [`OpsError::ConfirmationRequired`] when existing data would be replaced
/// without confirmation, and an error when the backup is missing, is not a valid
/// ironpipe database, needs a key that is missing or does not match, or cannot be
/// copied.
pub async fn restore_backup(
    config: &Config,
    source: &Path,
    confirmed: bool,
) -> Result<RestoreReport, OpsError> {
    let (source_db, source_key) = resolve_source(source)?;
    let target_db = config.db_path();
    let target_exists = target_db.is_file();
    if target_db.exists() && !target_exists {
        return Err(OpsError::Invalid(format!(
            "{} is not a regular file",
            target_db.display()
        )));
    }
    if target_exists && !confirmed {
        return Err(OpsError::ConfirmationRequired { path: target_db });
    }

    create_private_dir(&config.data_dir).map_err(|error| OpsError::io(&config.data_dir, error))?;
    let work_dir = config
        .data_dir
        .join(format!(".restore-{}", Uuid::now_v7().simple()));
    std::fs::create_dir(&work_dir).map_err(|error| OpsError::io(&work_dir, error))?;
    if let Err(error) = super::restrict_dir(&work_dir) {
        let _ = std::fs::remove_dir(&work_dir);
        return Err(OpsError::io(&work_dir, error));
    }

    let result = restore_in_work_dir(
        config,
        &target_db,
        target_exists,
        &source_db,
        source_key.as_deref(),
        &work_dir,
    )
    .await;
    let _ = std::fs::remove_dir_all(&work_dir);
    result
}

async fn restore_in_work_dir(
    config: &Config,
    target_db: &Path,
    target_exists: bool,
    source_db: &Path,
    source_key: Option<&Path>,
    work_dir: &Path,
) -> Result<RestoreReport, OpsError> {
    let staged_db = work_dir.join(DATABASE_FILE_NAME);
    copy_private_file(source_db, &staged_db)?;
    check_sqlite_header(&staged_db)?;

    let health = inspect_database(&staged_db).await?;
    if !health.integrity_ok() {
        return Err(OpsError::Invalid(format!(
            "the backup database failed its integrity check: {}",
            health.integrity.join("; ")
        )));
    }
    if health.from_newer_version()
        || health.user_version > i64::from(ironpipe_store::SCHEMA_VERSION)
    {
        return Err(OpsError::Invalid(
            "the backup was created by a newer version of ironpipe".into(),
        ));
    }
    if !health.has_schema {
        return Err(OpsError::Invalid(
            "the backup does not contain an ironpipe database schema".into(),
        ));
    }

    let key_text = read_restore_key(config, source_key)?;
    if health.key_check_present {
        let Some(key_text) = key_text.as_deref() else {
            return Err(OpsError::Invalid(format!(
                "the backup database needs its encryption key, but no key was found; include \
                 the key in the backup, set IRONPIPE_KEY, or copy the key file to {} first",
                config.key_path().display()
            )));
        };
        let store = Arc::new(SqliteStore::open_read_only(&staged_db).await?);
        let store_dyn: Arc<dyn Store> = store.clone();
        let verification =
            SecretService::open(store_dyn, work_dir, Some(key_text.to_owned())).await;
        store.close().await;
        verification?;
    }

    // Stage the backed-up key before touching the live files, so a write failure
    // cannot leave a restored database with no matching key.
    let staged_key = match source_key {
        Some(path) => {
            let bytes = std::fs::read(path).map_err(|error| OpsError::io(path, error))?;
            let staged = work_dir.join("staged-key");
            write_private_file(&staged, &bytes)?;
            Some(staged)
        }
        None => None,
    };

    // Replace the database atomically. Move the old file aside first so a failure
    // can put it back, and remove old WAL/SHM files so they cannot be replayed
    // over the restored database.
    let old_db = work_dir.join("previous.db");
    if target_exists {
        std::fs::rename(target_db, &old_db).map_err(|error| OpsError::io(target_db, error))?;
    }
    remove_db_sidecars(target_db);
    if let Err(error) = std::fs::rename(&staged_db, target_db) {
        rollback_database(target_db, &old_db, target_exists);
        return Err(OpsError::io(target_db, error));
    }

    let mut key_restored = false;
    if let Some(staged_key) = staged_key {
        let key_target = config.key_path();
        let previous_key = work_dir.join("previous-key");
        let had_key = key_target.is_file();
        if had_key && let Err(error) = std::fs::rename(&key_target, &previous_key) {
            rollback_database(target_db, &old_db, target_exists);
            return Err(OpsError::io(&key_target, error));
        }
        if let Err(error) = std::fs::rename(&staged_key, &key_target) {
            if had_key {
                let _ = std::fs::rename(&previous_key, &key_target);
            }
            rollback_database(target_db, &old_db, target_exists);
            return Err(OpsError::io(&key_target, error));
        }
        if let Err(error) = restrict_file(&key_target) {
            return Err(OpsError::io(&key_target, error));
        }
        key_restored = true;
    }

    let bytes = std::fs::metadata(target_db)
        .map_err(|error| OpsError::io(target_db, error))?
        .len();
    tracing::info!(
        database = %target_db.display(),
        replaced = target_exists,
        key_restored,
        bytes,
        "backup restored"
    );
    Ok(RestoreReport {
        database: target_db.to_path_buf(),
        replaced: target_exists,
        key_restored,
        bytes,
    })
}

fn check_sqlite_header(path: &Path) -> Result<(), OpsError> {
    use std::io::Read as _;
    let mut header = [0_u8; 16];
    let mut file = std::fs::File::open(path).map_err(|error| OpsError::io(path, error))?;
    file.read_exact(&mut header)
        .map_err(|error| OpsError::io(path, error))?;
    if &header != b"SQLite format 3\0" {
        return Err(OpsError::Invalid(format!(
            "{} is not a SQLite database",
            path.display()
        )));
    }
    Ok(())
}

fn resolve_source(source: &Path) -> Result<(PathBuf, Option<PathBuf>), OpsError> {
    let metadata = std::fs::metadata(source).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            OpsError::Invalid(format!("backup path {} was not found", source.display()))
        } else {
            OpsError::io(source, error)
        }
    })?;
    let (database, key) = if metadata.is_dir() {
        (source.join(DATABASE_FILE_NAME), source.join(KEY_FILE_NAME))
    } else if metadata.is_file() {
        (source.to_path_buf(), PathBuf::new())
    } else {
        return Err(OpsError::Invalid(format!(
            "backup path {} is not a file or directory",
            source.display()
        )));
    };
    if !database.is_file() {
        return Err(OpsError::Invalid(format!(
            "the backup database {} was not found",
            database.display()
        )));
    }
    let key = key.is_file().then_some(key);
    Ok((database, key))
}

fn read_restore_key(
    config: &Config,
    source_key: Option<&Path>,
) -> Result<Option<String>, OpsError> {
    let bytes = match source_key {
        Some(path) => Some(std::fs::read(path).map_err(|error| OpsError::io(path, error))?),
        None => match env_key() {
            Some(key) => Some(key.into_bytes()),
            None => {
                let target_key = config.key_path();
                match std::fs::read(&target_key) {
                    Ok(bytes) => Some(bytes),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => return Err(OpsError::io(&target_key, error)),
                }
            }
        },
    };
    match bytes {
        Some(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| OpsError::Invalid("the encryption key is not valid text".into())),
        None => Ok(None),
    }
}

fn read_key_material(config: &Config) -> Result<Vec<u8>, OpsError> {
    if let Some(key) = env_key() {
        let mut bytes = key.into_bytes();
        bytes.push(b'\n');
        return Ok(bytes);
    }
    let key_path = config.key_path();
    match std::fs::read(&key_path) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(OpsError::Invalid(format!(
                "--include-key was requested, but no key was found; set IRONPIPE_KEY or restore \
                 the key file at {}",
                key_path.display()
            )))
        }
        Err(error) => Err(OpsError::io(&key_path, error)),
    }
}

fn env_key() -> Option<String> {
    std::env::var("IRONPIPE_KEY")
        .ok()
        .map(|key| key.trim().to_owned())
        .filter(|key| !key.is_empty())
}

fn prepare_destination(dest: &Path) -> Result<(), OpsError> {
    match std::fs::metadata(dest) {
        Ok(metadata) if !metadata.is_dir() => Err(OpsError::Invalid(format!(
            "backup destination {} is not a directory",
            dest.display()
        ))),
        Ok(_) => {
            let mut entries = std::fs::read_dir(dest).map_err(|error| OpsError::io(dest, error))?;
            if entries.next().is_some() {
                return Err(OpsError::Invalid(format!(
                    "backup destination {} is not empty; choose a new directory",
                    dest.display()
                )));
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            create_private_dir(dest).map_err(|error| OpsError::io(dest, error))
        }
        Err(error) => Err(OpsError::io(dest, error)),
    }
}

fn copy_private_file(source: &Path, dest: &Path) -> Result<(), OpsError> {
    let metadata = std::fs::metadata(source).map_err(|error| OpsError::io(source, error))?;
    if !metadata.is_file() {
        return Err(OpsError::Invalid(format!(
            "{} is not a regular file",
            source.display()
        )));
    }
    std::fs::copy(source, dest).map_err(|error| OpsError::io(dest, error))?;
    restrict_file(dest).map_err(|error| OpsError::io(dest, error))?;
    Ok(())
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), OpsError> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|error| OpsError::io(path, error))?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = std::fs::remove_file(path);
        return Err(OpsError::io(path, error));
    }
    restrict_file(path).map_err(|error| OpsError::io(path, error))?;
    Ok(())
}

fn rollback_database(target_db: &Path, old_db: &Path, target_exists: bool) {
    if target_exists {
        let _ = std::fs::remove_file(target_db);
        let _ = std::fs::rename(old_db, target_db);
    } else {
        let _ = std::fs::remove_file(target_db);
    }
    remove_db_sidecars(target_db);
}

fn remove_db_sidecars(db: &Path) {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = db.as_os_str().to_os_string();
        sidecar.push(suffix);
        let sidecar = PathBuf::from(sidecar);
        match std::fs::remove_file(&sidecar) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(
                path = %sidecar.display(),
                %error,
                "could not remove an old database sidecar"
            ),
        }
    }
}
