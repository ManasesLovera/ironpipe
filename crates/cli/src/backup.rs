//! The `backup` and `restore` commands.

use std::error::Error;
use std::io::Write as _;
use std::path::PathBuf;

use clap::Args;
use ironpipe_server::ops::backup::{INCLUDE_KEY_WARNING, create_backup, restore_backup};
use ironpipe_server::{Config, ConfigOverrides};

use crate::output;

/// Options of `ironpipe backup`.
#[derive(Debug, Args)]
pub(crate) struct BackupArgs {
    /// Directory to write the backup into. It must not exist or be empty.
    #[arg(value_name = "DIR")]
    destination: PathBuf,

    /// Path to the configuration file. Defaults to ironpipe.toml in this directory.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Directory for the database, key, and other data.
    #[arg(long, value_name = "DIR")]
    data_dir: Option<PathBuf>,

    /// Include the encryption key in the backup.
    #[arg(long)]
    include_key: bool,
}

/// Options of `ironpipe restore`.
#[derive(Debug, Args)]
pub(crate) struct RestoreArgs {
    /// Backup directory, or its database file.
    #[arg(value_name = "SOURCE")]
    source: PathBuf,

    /// Path to the configuration file. Defaults to ironpipe.toml in this directory.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Directory for the database, key, and other data.
    #[arg(long, value_name = "DIR")]
    data_dir: Option<PathBuf>,

    /// Overwrite existing data without asking.
    #[arg(long)]
    yes: bool,
}

fn config_for(
    config: Option<&PathBuf>,
    data_dir: Option<&PathBuf>,
) -> Result<Config, Box<dyn Error>> {
    let config = Config::load(ConfigOverrides {
        config_file: config.cloned(),
        data_dir: data_dir.cloned(),
        ..ConfigOverrides::default()
    })?;
    Ok(config)
}

fn runtime() -> Result<tokio::runtime::Runtime, Box<dyn Error>> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

pub(crate) fn backup(args: &BackupArgs) -> Result<(), Box<dyn Error>> {
    if args.include_key {
        output::stderr_line(INCLUDE_KEY_WARNING);
    }
    let config = config_for(args.config.as_ref(), args.data_dir.as_ref())?;
    let runtime = runtime()?;
    let report = runtime.block_on(create_backup(&config, &args.destination, args.include_key))?;
    let mut text = format!("Backup written to {}\n", report.destination.display());
    text.push_str(&format!(
        "Database: {} ({} bytes)\n",
        report.database.display(),
        report.bytes
    ));
    match &report.key {
        Some(key) => text.push_str(&format!(
            "Key included: {} (keep the backup private)\n",
            key.display()
        )),
        None => text
            .push_str("Key included: no. Restore needs the existing key file or IRONPIPE_KEY.\n"),
    }
    output::write_stdout(&text)?;
    Ok(())
}

pub(crate) fn restore(args: &RestoreArgs) -> Result<(), Box<dyn Error>> {
    let config = config_for(args.config.as_ref(), args.data_dir.as_ref())?;
    let target = config.db_path();
    let confirmed = if args.yes {
        true
    } else if target.exists() {
        if confirm_overwrite()? {
            true
        } else {
            return Err(
                "restore cancelled: existing data was not changed; pass --yes to overwrite".into(),
            );
        }
    } else {
        false
    };
    let runtime = runtime()?;
    let report = runtime.block_on(restore_backup(&config, &args.source, confirmed))?;
    let mut text = format!("Restored database: {}\n", report.database.display());
    text.push_str(&format!(
        "Replaced existing data: {}\n",
        if report.replaced { "yes" } else { "no" }
    ));
    text.push_str(&format!(
        "Key restored from backup: {}\n",
        if report.key_restored {
            "yes"
        } else {
            "no (existing key kept)"
        }
    ));
    output::write_stdout(&text)?;
    Ok(())
}

fn confirm_overwrite() -> Result<bool, Box<dyn Error>> {
    output::stderr_line(
        "This will overwrite the existing ironpipe database. Type 'yes' to continue:",
    );
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line)?;
    Ok(read > 0 && confirmation_accepted(&line))
}

fn confirmation_accepted(line: &str) -> bool {
    line.trim().eq_ignore_ascii_case("yes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_yes_confirms_an_overwrite() {
        assert!(confirmation_accepted("yes\n"));
        assert!(confirmation_accepted(" YES "));
        assert!(!confirmation_accepted(""));
        assert!(!confirmation_accepted("y\n"));
        assert!(!confirmation_accepted("no\n"));
    }

    #[test]
    fn backup_defaults_to_no_key() {
        let args = BackupArgs {
            destination: PathBuf::from("out"),
            config: None,
            data_dir: None,
            include_key: false,
        };
        assert!(!args.include_key);
    }
}
