//! The `serve` and `reset-password` commands.

use std::error::Error;
use std::io::BufRead as _;
use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Args;
use ironpipe_server::{AppState, Config, ConfigOverrides};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::output;

/// Options of `ironpipe serve`.
#[derive(Args)]
pub(crate) struct ServeArgs {
    /// Path to the configuration file. Defaults to ironpipe.toml in this directory.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Address to listen on, such as 127.0.0.1:7878.
    #[arg(long, value_name = "ADDR")]
    listen: Option<SocketAddr>,

    /// Public URL used for cookies and origin checks.
    #[arg(long, value_name = "URL")]
    public_url: Option<String>,

    /// Directory for the database, key, and other data.
    #[arg(long, value_name = "DIR")]
    data_dir: Option<PathBuf>,

    /// Maximum runs that execute at once.
    #[arg(long, value_name = "N")]
    max_concurrent_runs: Option<usize>,

    /// Days finished runs are kept.
    #[arg(long, value_name = "DAYS")]
    run_retention_days: Option<u32>,

    /// Largest accepted request body in bytes.
    #[arg(long, value_name = "BYTES")]
    max_body_bytes: Option<usize>,

    /// Stop workflows from calling private network addresses.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    block_private_networks: Option<bool>,
}

impl ServeArgs {
    fn overrides(&self) -> ConfigOverrides {
        ConfigOverrides {
            config_file: self.config.clone(),
            listen: self.listen,
            public_url: self.public_url.clone(),
            data_dir: self.data_dir.clone(),
            max_concurrent_runs: self.max_concurrent_runs,
            run_retention_days: self.run_retention_days,
            max_body_bytes: self.max_body_bytes,
            block_private_networks: self.block_private_networks,
        }
    }
}

pub(crate) fn run(args: &ServeArgs) -> Result<(), Box<dyn Error>> {
    ironpipe_server::ops::logging::init();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(serve(args))
}

async fn serve(args: &ServeArgs) -> Result<(), Box<dyn Error>> {
    let config = Config::load(args.overrides())?;
    let listen = config.listen;
    let listener = TcpListener::bind(listen).await.map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("could not listen on {listen}: {error}"),
        )
    })?;
    // Settings saved in the database replace configured values while the state opens.
    let configured_url = config.public_url.clone();
    let state = AppState::open(config).await?;

    let bound = listener.local_addr()?;
    let public_url = state.config().public_url.as_str().trim_end_matches('/');
    output::stderr_line(format!(
        "ironpipe is listening on http://{bound} (open {public_url})"
    ));
    if args.public_url.is_some() && state.config().public_url != configured_url {
        let configured = configured_url.as_str().trim_end_matches('/');
        output::stderr_line(format!(
            "warning: the public URL saved in Settings ({public_url}) overrides --public-url {configured}"
        ));
    }
    tracing::info!(address = %bound, "server listening");
    if let Some(code) = state.setup_code() {
        output::stderr_line(format!("Setup code: {code}"));
        output::stderr_line(
            "Enter this code on the setup page. A new code is printed on every start.",
        );
    }

    let shutdown = CancellationToken::new();
    let server = ironpipe_server::run(state, listener, shutdown.clone());
    tokio::pin!(server);
    let result = tokio::select! {
        result = &mut server => result,
        _ = shutdown_signal() => {
            shutdown.cancel();
            server.await
        }
    };
    result?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            output::stderr_line(format!("warning: could not listen for Ctrl+C: {error}"));
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                if terminate.recv().await.is_none() {
                    output::stderr_line(
                        "warning: the termination signal listener closed unexpectedly",
                    );
                    std::future::pending::<()>().await;
                }
            }
            Err(error) => {
                output::stderr_line(format!(
                    "warning: could not listen for termination signals: {error}"
                ));
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

/// Options of `ironpipe reset-password`.
#[derive(Args)]
pub(crate) struct ResetPasswordArgs {
    /// Path to the configuration file. Defaults to ironpipe.toml in this directory.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Directory of the database.
    #[arg(long, value_name = "DIR")]
    data_dir: Option<PathBuf>,

    /// Read the new password from standard input instead of prompting.
    #[arg(long)]
    password_stdin: bool,
}

pub(crate) fn reset_password(args: &ResetPasswordArgs) -> Result<(), Box<dyn Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(reset_password_command(args))
}

async fn reset_password_command(args: &ResetPasswordArgs) -> Result<(), Box<dyn Error>> {
    let config = Config::load(ConfigOverrides {
        config_file: args.config.clone(),
        data_dir: args.data_dir.clone(),
        ..ConfigOverrides::default()
    })?;
    let password = if args.password_stdin {
        read_password_stdin()?
    } else {
        let password = rpassword::prompt_password("New password: ")?;
        let confirmation = rpassword::prompt_password("Confirm password: ")?;
        if password != confirmation {
            return Err("The passwords do not match.".into());
        }
        password
    };
    ironpipe_server::reset_password(&config.db_path(), &password).await?;
    output::write_stdout("Password changed. All browser sessions were signed out.\n")?;
    Ok(())
}

fn read_password_stdin() -> Result<String, Box<dyn Error>> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(trim_line_ending(&line).to_owned())
}

fn trim_line_ending(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_lines_are_trimmed_of_only_the_line_ending() {
        assert_eq!(trim_line_ending("secret pass\n"), "secret pass");
        assert_eq!(trim_line_ending("secret pass\r\n"), "secret pass");
        assert_eq!(trim_line_ending("secret pass"), "secret pass");
    }

    #[test]
    fn serve_flags_become_overrides() {
        let args = ServeArgs {
            config: Some(PathBuf::from("custom.toml")),
            listen: Some("127.0.0.1:9999".parse().unwrap()),
            public_url: Some("https://example.com".to_owned()),
            data_dir: Some(PathBuf::from("/tmp/data")),
            max_concurrent_runs: Some(4),
            run_retention_days: Some(10),
            max_body_bytes: Some(2048),
            block_private_networks: Some(true),
        };
        let overrides = args.overrides();
        assert_eq!(overrides.config_file, Some(PathBuf::from("custom.toml")));
        assert_eq!(overrides.listen.map(|addr| addr.port()), Some(9999));
        assert_eq!(overrides.public_url.as_deref(), Some("https://example.com"));
        assert_eq!(overrides.data_dir, Some(PathBuf::from("/tmp/data")));
        assert_eq!(overrides.max_concurrent_runs, Some(4));
        assert_eq!(overrides.run_retention_days, Some(10));
        assert_eq!(overrides.max_body_bytes, Some(2048));
        assert_eq!(overrides.block_private_networks, Some(true));
    }
}
