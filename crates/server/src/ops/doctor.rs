//! Health checks behind `ironpipe doctor`.
//!
//! The checks only read files and the database: they never create a key, migrate a
//! schema, or write settings. Each check reports a stable name, a status, and a
//! message that contains no secret values.

use std::path::Path;

use ironpipe_core::store::Store;
use ironpipe_store::{DatabaseHealth, SCHEMA_VERSION, SqliteStore, inspect_database};
use std::sync::Arc;

use crate::config::Config;
use crate::secrets::SecretService;

/// Warning threshold for available disk space: 512 MiB.
pub const LOW_DISK_WARNING_BYTES: u64 = 512 * 1024 * 1024;
/// Failure threshold for available disk space: 32 MiB.
pub const LOW_DISK_FAIL_BYTES: u64 = 32 * 1024 * 1024;

/// Outcome of one doctor check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    /// The check passed.
    Ok,
    /// The check found something to fix before it becomes a problem.
    Warning,
    /// The check failed.
    Failed,
}

impl CheckStatus {
    /// Stable lowercase label for output.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warning => "warn",
            Self::Failed => "fail",
        }
    }
}

/// One named check and its result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorCheck {
    /// Stable check name, such as `database` or `disk space`.
    pub name: &'static str,
    /// Outcome.
    pub status: CheckStatus,
    /// Human-readable detail without secrets.
    pub detail: String,
}

/// The full doctor report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorReport {
    /// Checks in display order.
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    /// How many checks failed.
    #[must_use]
    pub fn failures(&self) -> usize {
        self.checks
            .iter()
            .filter(|check| check.status == CheckStatus::Failed)
            .count()
    }

    /// How many checks warned.
    #[must_use]
    pub fn warnings(&self) -> usize {
        self.checks
            .iter()
            .filter(|check| check.status == CheckStatus::Warning)
            .count()
    }

    /// Whether every check passed without failures or warnings.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.failures() == 0 && self.warnings() == 0
    }
}

/// Runs every check against `config` and returns the report.
///
/// The checks cover configuration, file permissions, database health, the
/// encryption key match, and available disk space. Nothing is written.
pub async fn diagnose(config: &Config) -> DoctorReport {
    let configuration = configuration_check(config);
    let permissions = permissions_check(config);
    let (database, health) = database_check(config).await;
    let key = key_check(config, health.as_ref()).await;
    let disk = disk_check(config);

    DoctorReport {
        checks: vec![configuration, permissions, database, key, disk],
    }
}

/// Reports a configuration file that could not be loaded as a failed check.
#[must_use]
pub fn configuration_error(message: String) -> DoctorReport {
    DoctorReport {
        checks: vec![DoctorCheck {
            name: "configuration",
            status: CheckStatus::Failed,
            detail: message,
        }],
    }
}

fn configuration_check(config: &Config) -> DoctorCheck {
    DoctorCheck {
        name: "configuration",
        status: CheckStatus::Ok,
        detail: format!(
            "data_dir={}, listen={}, public_url={}, run_retention_days={}, \
             max_concurrent_runs={}, max_body_bytes={}, block_private_networks={}",
            config.data_dir.display(),
            config.listen,
            config.public_url.as_str().trim_end_matches('/'),
            config.run_retention_days,
            config.max_concurrent_runs,
            config.max_body_bytes,
            config.block_private_networks,
        ),
    }
}

fn permissions_check(config: &Config) -> DoctorCheck {
    let mut issues = Vec::new();
    let data_dir = &config.data_dir;
    match std::fs::symlink_metadata(data_dir) {
        Ok(metadata) if !metadata.is_dir() => issues.push(format!(
            "data directory {} is not a directory",
            data_dir.display()
        )),
        Ok(metadata) => {
            if let Some(mode) = mode_bits(&metadata)
                && mode & 0o077 != 0
            {
                issues.push(format!(
                    "data directory {} is accessible to other users (mode {mode:o}); run chmod 700",
                    data_dir.display()
                ));
            }
            check_private_file(
                &config.db_path(),
                "database file",
                0o600,
                false,
                &mut issues,
            );
            check_private_file(&config.key_path(), "key file", 0o600, false, &mut issues);
            check_private_file(
                &data_dir.join("backups"),
                "backup directory",
                0o700,
                true,
                &mut issues,
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => issues.push(format!(
            "data directory {} does not exist; create it with mode 700 or start the server",
            data_dir.display()
        )),
        Err(error) => issues.push(format!(
            "could not read data directory {}: {error}",
            data_dir.display()
        )),
    }

    if issues.is_empty() {
        DoctorCheck {
            name: "permissions",
            status: CheckStatus::Ok,
            detail: permissions_ok_detail(config),
        }
    } else {
        DoctorCheck {
            name: "permissions",
            status: CheckStatus::Failed,
            detail: issues.join("; "),
        }
    }
}

fn permissions_ok_detail(config: &Config) -> String {
    #[cfg(unix)]
    {
        let mut checked = vec![format!("{} mode 700", config.data_dir.display())];
        if config.db_path().exists() {
            checked.push("database mode 600".to_owned());
        }
        if config.key_path().exists() {
            checked.push("key mode 600".to_owned());
        }
        format!("private permissions: {}", checked.join(", "))
    }
    #[cfg(not(unix))]
    {
        format!(
            "{} exists; permission modes are not checked on this platform",
            config.data_dir.display()
        )
    }
}

fn check_private_file(
    path: &Path,
    label: &str,
    expected: u32,
    expect_directory: bool,
    issues: &mut Vec<String>,
) {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if expect_directory {
                if !metadata.is_dir() {
                    issues.push(format!("{label} {} is not a directory", path.display()));
                    return;
                }
            } else if !metadata.is_file() {
                issues.push(format!("{label} {} is not a regular file", path.display()));
                return;
            }
            if let Some(mode) = mode_bits(&metadata)
                && mode & 0o077 != 0
            {
                issues.push(format!(
                    "{label} {} is accessible to other users (mode {mode:o}); run chmod {expected:o}",
                    path.display()
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => issues.push(format!(
            "could not read {label} {}: {error}",
            path.display()
        )),
    }
}

#[cfg(unix)]
fn mode_bits(metadata: &std::fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt as _;
    Some(metadata.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn mode_bits(_metadata: &std::fs::Metadata) -> Option<u32> {
    None
}

async fn database_check(config: &Config) -> (DoctorCheck, Option<DatabaseHealth>) {
    let db = config.db_path();
    if !db.is_file() {
        let detail = if db.exists() {
            format!("{} is not a regular file", db.display())
        } else {
            format!(
                "database {} does not exist; start the server once to create it",
                db.display()
            )
        };
        return (
            DoctorCheck {
                name: "database",
                status: CheckStatus::Failed,
                detail,
            },
            None,
        );
    }

    let health = match inspect_database(&db).await {
        Ok(health) => health,
        Err(error) => {
            return (
                DoctorCheck {
                    name: "database",
                    status: CheckStatus::Failed,
                    detail: format!("could not read the database: {error}"),
                },
                None,
            );
        }
    };

    if !health.integrity_ok() {
        let summary = if health.integrity.is_empty() {
            "no result".to_owned()
        } else {
            health.integrity.join("; ")
        };
        return (
            DoctorCheck {
                name: "database",
                status: CheckStatus::Failed,
                detail: format!("integrity check failed: {summary}"),
            },
            Some(health),
        );
    }
    if health.from_newer_version() || health.user_version > i64::from(SCHEMA_VERSION) {
        return (
            DoctorCheck {
                name: "database",
                status: CheckStatus::Failed,
                detail: "the database was created by a newer version of ironpipe".to_owned(),
            },
            Some(health),
        );
    }
    if !health.has_schema {
        return (
            DoctorCheck {
                name: "database",
                status: CheckStatus::Failed,
                detail:
                    "the database has no ironpipe schema yet; start the server to initialize it"
                        .to_owned(),
            },
            Some(health),
        );
    }

    let applied = health.applied_migration.unwrap_or(0);
    let pending = health.pending_migrations();
    if pending > 0 {
        return (
            DoctorCheck {
                name: "database",
                status: CheckStatus::Warning,
                detail: format!(
                    "integrity ok, schema v{applied} with {pending} pending migration(s) to \
                     v{}; start the server to back up and migrate it",
                    health.latest_migration
                ),
            },
            Some(health),
        );
    }

    let detail = format!(
        "integrity ok, schema v{applied} of v{}, {} bytes",
        health.latest_migration, health.size_bytes
    );
    (
        DoctorCheck {
            name: "database",
            status: CheckStatus::Ok,
            detail,
        },
        Some(health),
    )
}

async fn key_check(config: &Config, health: Option<&DatabaseHealth>) -> DoctorCheck {
    let Some(health) = health else {
        return DoctorCheck {
            name: "key",
            status: CheckStatus::Warning,
            detail: "not checked because the database could not be read".to_owned(),
        };
    };
    if !health.key_check_present {
        return DoctorCheck {
            name: "key",
            status: CheckStatus::Warning,
            detail: "the database has no key check yet; it is created on the first start"
                .to_owned(),
        };
    }

    let (key, source) = match configured_key(config) {
        Ok(Some(pair)) => pair,
        Ok(None) => {
            return DoctorCheck {
                name: "key",
                status: CheckStatus::Failed,
                detail: format!(
                    "the database needs its encryption key, but no key was found; set \
                     IRONPIPE_KEY or restore the key file at {}",
                    config.key_path().display()
                ),
            };
        }
        Err(message) => {
            return DoctorCheck {
                name: "key",
                status: CheckStatus::Failed,
                detail: message,
            };
        }
    };

    let db = config.db_path();
    let store = match SqliteStore::open_read_only(&db).await {
        Ok(store) => Arc::new(store),
        Err(error) => {
            return DoctorCheck {
                name: "key",
                status: CheckStatus::Failed,
                detail: format!("could not open the database to check the key: {error}"),
            };
        }
    };
    let store_dyn: Arc<dyn Store> = store.clone();
    let verification = SecretService::open(store_dyn, &config.data_dir, Some(key)).await;
    store.close().await;

    match verification {
        Ok(_) => DoctorCheck {
            name: "key",
            status: CheckStatus::Ok,
            detail: format!("the encryption key from {source} matches the database"),
        },
        Err(error) => DoctorCheck {
            name: "key",
            status: CheckStatus::Failed,
            detail: format!("the encryption key check failed: {error}"),
        },
    }
}

fn configured_key(config: &Config) -> Result<Option<(String, &'static str)>, String> {
    if let Ok(raw) = std::env::var("IRONPIPE_KEY") {
        let key = raw.trim();
        if !key.is_empty() {
            return Ok(Some((key.to_owned(), "IRONPIPE_KEY")));
        }
    }
    let path = config.key_path();
    match std::fs::read(&path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => Ok(Some((text, "the key file"))),
            Err(_) => Err(format!("the key file {} is not valid text", path.display())),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "could not read the key file {}: {error}",
            path.display()
        )),
    }
}

fn disk_check(config: &Config) -> DoctorCheck {
    let probe = config
        .data_dir
        .ancestors()
        .find(|path| path.exists())
        .unwrap_or_else(|| Path::new("."));
    let available = match fs4::available_space(probe) {
        Ok(bytes) => bytes,
        Err(error) => {
            return DoctorCheck {
                name: "disk space",
                status: CheckStatus::Warning,
                detail: format!(
                    "could not read available disk space near {}: {error}",
                    probe.display()
                ),
            };
        }
    };
    let total = fs4::total_space(probe).ok();
    let detail = match total {
        Some(total) => format!(
            "{} available of {} total near {}",
            format_bytes(available),
            format_bytes(total),
            probe.display()
        ),
        None => format!(
            "{} available near {}",
            format_bytes(available),
            probe.display()
        ),
    };
    let status = if available < LOW_DISK_FAIL_BYTES {
        CheckStatus::Failed
    } else if available < LOW_DISK_WARNING_BYTES {
        CheckStatus::Warning
    } else {
        CheckStatus::Ok
    };
    DoctorCheck {
        name: "disk space",
        status,
        detail,
    }
}

/// Formats a byte count with binary units.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
