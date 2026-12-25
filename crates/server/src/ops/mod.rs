//! Operations: backup, health checks, retention, logs, and metrics.
//!
//! Everything here is safe to run while the server handles runs. Backups use a
//! consistent read snapshot, retention deletes only finished runs in small batches,
//! the doctor checks never write, and metrics stay off until enabled. None of the
//! output in this module contains workflow data or secret values.

pub mod backup;
pub mod doctor;
pub mod logging;
pub mod metrics;
pub mod retention;

use std::path::PathBuf;

use axum::Router;
use ironpipe_core::store::StoreError;

use crate::secrets::SecretsError;
use crate::state::AppState;

/// A failure in an operational command.
#[derive(Debug, thiserror::Error)]
pub enum OpsError {
    /// A file or directory operation failed.
    #[error("could not access {path}: {source}")]
    Io {
        /// The path involved.
        path: PathBuf,
        /// Why it failed.
        #[source]
        source: std::io::Error,
    },
    /// The store reported a failure.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The encryption key could not be read or does not match the database.
    #[error(transparent)]
    Secrets(#[from] SecretsError),
    /// The requested operation is not valid for these files.
    #[error("{0}")]
    Invalid(String),
    /// Replacing existing data needs an explicit confirmation.
    #[error(
        "refusing to overwrite existing data at {path} without confirmation; pass --yes to confirm"
    )]
    ConfirmationRequired {
        /// The database that would be replaced.
        path: PathBuf,
    },
}

impl OpsError {
    /// Wraps an I/O error with the path involved.
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

pub(crate) fn router() -> Router<AppState> {
    Router::new().merge(metrics::router())
}

/// Restricts a file to its owner on Unix.
pub(crate) fn restrict_file(path: &std::path::Path) -> std::io::Result<()> {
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

/// Restricts a directory to its owner on Unix.
pub(crate) fn restrict_dir(path: &std::path::Path) -> std::io::Result<()> {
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

/// Creates a directory, including parents, with owner-only permissions on Unix.
pub(crate) fn create_private_dir(path: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    restrict_dir(path)
}
