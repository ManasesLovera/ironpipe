//! The `doctor` command.

use std::error::Error;
use std::path::PathBuf;

use clap::Args;
use ironpipe_server::ops::doctor::{CheckStatus, DoctorReport, configuration_error, diagnose};
use ironpipe_server::{Config, ConfigOverrides};

use crate::output;

/// Options of `ironpipe doctor`.
#[derive(Debug, Args)]
pub(crate) struct DoctorArgs {
    /// Path to the configuration file. Defaults to ironpipe.toml in this directory.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Directory for the database, key, and other data.
    #[arg(long, value_name = "DIR")]
    data_dir: Option<PathBuf>,
}

pub(crate) fn run(args: &DoctorArgs) -> Result<(), Box<dyn Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let config = match Config::load(ConfigOverrides {
        config_file: args.config.clone(),
        data_dir: args.data_dir.clone(),
        ..ConfigOverrides::default()
    }) {
        Ok(config) => config,
        Err(error) => {
            let report = configuration_error(error.to_string());
            print_report(&report)?;
            return Err(format!("doctor found {} problem(s)", report.failures()).into());
        }
    };
    let report = runtime.block_on(diagnose(&config));
    print_report(&report)?;
    if report.failures() > 0 {
        return Err(format!("doctor found {} problem(s)", report.failures()).into());
    }
    Ok(())
}

fn print_report(report: &DoctorReport) -> Result<(), std::io::Error> {
    let mut text = String::new();
    for check in &report.checks {
        let marker = match check.status {
            CheckStatus::Ok => "ok",
            CheckStatus::Warning => "warn",
            CheckStatus::Failed => "fail",
        };
        use std::fmt::Write as _;
        let _ = writeln!(text, "[{marker}] {}: {}", check.name, check.detail);
    }
    let failures = report.failures();
    let warnings = report.warnings();
    use std::fmt::Write as _;
    let _ = writeln!(
        text,
        "{} check(s), {warnings} warning(s), {failures} failure(s)",
        report.checks.len()
    );
    output::write_stdout(&text)
}
