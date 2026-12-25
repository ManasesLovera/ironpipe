//! The ironpipe binary.

mod args;
mod backup;
mod doctor;
mod nodes;
mod output;
mod run;
mod serve;
mod validate;

use std::{error::Error, process::ExitCode};

use clap::{CommandFactory, Parser};

use crate::args::{Cli, Command};

fn main() -> ExitCode {
    let command = Cli::parse().command;
    let result: Result<(), Box<dyn Error>> = match command {
        Some(Command::Run(args)) => return run::run(args),
        Some(Command::Validate(args)) => return validate::run(args),
        Some(Command::Nodes(args)) => return nodes::run(args),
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
            output::stderr_line(format!("error: {error}"));
            ExitCode::FAILURE
        }
    }
}
