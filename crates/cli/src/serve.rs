//! The `serve` and `reset-password` commands.

use std::error::Error;

use clap::Args;

/// Options of `ironpipe serve`.
#[derive(Args)]
pub(crate) struct ServeArgs {}

pub(crate) fn run(_args: &ServeArgs) -> Result<(), Box<dyn Error>> {
    Err("`ironpipe serve` is not available yet".into())
}

/// Options of `ironpipe reset-password`.
#[derive(Args)]
pub(crate) struct ResetPasswordArgs {}

pub(crate) fn reset_password(_args: &ResetPasswordArgs) -> Result<(), Box<dyn Error>> {
    Err("`ironpipe reset-password` is not available yet".into())
}
