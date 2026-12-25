//! The `backup` and `restore` commands.

use std::error::Error;

use clap::Args;

/// Options of `ironpipe backup`.
#[derive(Args)]
pub(crate) struct BackupArgs {}

pub(crate) fn backup(_args: &BackupArgs) -> Result<(), Box<dyn Error>> {
    Err("`ironpipe backup` is not available yet".into())
}

/// Options of `ironpipe restore`.
#[derive(Args)]
pub(crate) struct RestoreArgs {}

pub(crate) fn restore(_args: &RestoreArgs) -> Result<(), Box<dyn Error>> {
    Err("`ironpipe restore` is not available yet".into())
}
