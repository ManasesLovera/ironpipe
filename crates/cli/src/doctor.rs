//! The `doctor` command.

use std::error::Error;

use clap::Args;

/// Options of `ironpipe doctor`.
#[derive(Args)]
pub(crate) struct DoctorArgs {}

pub(crate) fn run(_args: &DoctorArgs) -> Result<(), Box<dyn Error>> {
    Err("`ironpipe doctor` is not available yet".into())
}
