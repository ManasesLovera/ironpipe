//! Command-line grammar of the `ironpipe` binary.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::{backup, doctor, output, serve};

/// Self-hosted workflow automation.
#[derive(Parser)]
#[command(name = "ironpipe", version, after_help = output::HELP_AFTER)]
pub(crate) struct Cli {
    /// The command to run. Without one, prints help.
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
}

/// The available commands.
#[derive(Subcommand)]
pub(crate) enum Command {
    /// Run a workflow file without a server
    Run(RunArgs),
    /// Validate a workflow file
    Validate(ValidateArgs),
    /// List the available step types
    Nodes(NodesArgs),
    /// Start the server
    Serve(serve::ServeArgs),
    /// Set a new owner password
    ResetPassword(serve::ResetPasswordArgs),
    /// Back up the database
    Backup(backup::BackupArgs),
    /// Restore a backup
    Restore(backup::RestoreArgs),
    /// Check the installation
    Doctor(doctor::DoctorArgs),
}

/// Options of `ironpipe run`.
#[derive(Debug, Args)]
#[command(after_help = output::RUN_HELP_AFTER)]
pub(crate) struct RunArgs {
    /// Workflow file to run.
    #[arg(value_name = "FILE")]
    pub(crate) file: PathBuf,

    /// Input items as a JSON object, an array of objects, or @FILE.
    #[arg(long, value_name = "JSON")]
    pub(crate) input: Option<String>,

    /// Step ID of the manual trigger to start. Defaults to the only manual trigger.
    #[arg(long, value_name = "ID")]
    pub(crate) trigger: Option<String>,

    /// Print one machine-readable JSON document on stdout.
    #[arg(long)]
    pub(crate) json: bool,

    /// Override the run timeout in milliseconds (0 disables it).
    #[arg(long, value_name = "MS")]
    pub(crate) timeout: Option<u64>,

    /// Store runs in DIR/ironpipe.db instead of an in-memory database.
    #[arg(long, value_name = "DIR")]
    pub(crate) data_dir: Option<PathBuf>,

    /// JSON file with offline credentials. Secrets are never accepted as arguments.
    #[arg(long, value_name = "FILE")]
    pub(crate) credentials: Option<PathBuf>,
}

/// Options of `ironpipe validate`.
#[derive(Debug, Args)]
pub(crate) struct ValidateArgs {
    /// Workflow file to validate.
    #[arg(value_name = "FILE")]
    pub(crate) file: PathBuf,

    /// Print the validation report as one JSON document on stdout.
    #[arg(long)]
    pub(crate) json: bool,
}

/// Options of `ironpipe nodes`.
#[derive(Debug, Args)]
pub(crate) struct NodesArgs {
    /// Print the step descriptors as one JSON document on stdout.
    #[arg(long)]
    pub(crate) json: bool,
}
