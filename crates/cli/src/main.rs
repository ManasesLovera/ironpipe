//! The ironpipe binary.

mod backup;
mod doctor;
mod serve;

use std::{error::Error, process::ExitCode};

use clap::{CommandFactory, Parser, Subcommand};

/// Self-hosted workflow automation.
#[derive(Parser)]
#[command(name = "ironpipe", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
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

fn main() -> ExitCode {
    let result: Result<(), Box<dyn Error>> = match Cli::parse().command {
        Some(Command::Serve(args)) => serve::run(&args),
        Some(Command::ResetPassword(args)) => serve::reset_password(&args),
        Some(Command::Backup(args)) => backup::backup(&args),
        Some(Command::Restore(args)) => backup::restore(&args),
        Some(Command::Doctor(args)) => doctor::run(&args),
        None => Cli::command().print_help().map_err(Into::into),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
