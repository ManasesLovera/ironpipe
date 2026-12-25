//! Structured logging setup for the server binary.
//!
//! Logs go to standard error. The level comes from `IRONPIPE_LOG_LEVEL`, then
//! `RUST_LOG`, and defaults to `info`. `IRONPIPE_LOG_FORMAT=json` switches the
//! output from human-readable lines to one JSON object per line. Fields such as
//! `run`, `step`, and `error` stay structured in both formats.
//!
//! Log lines never include workflow data, run input, or secret values.

use std::io::{IsTerminal as _, Write as _};

use tracing_subscriber::EnvFilter;

/// Environment variable that sets the log level or filter.
pub const LOG_LEVEL_ENV: &str = "IRONPIPE_LOG_LEVEL";
/// Environment variable that sets the log format (`text` or `json`).
pub const LOG_FORMAT_ENV: &str = "IRONPIPE_LOG_FORMAT";
/// Default log filter when no environment variable is set.
pub const DEFAULT_LOG_FILTER: &str = "info";

/// The resolved logging configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogConfig {
    /// Level or `RUST_LOG`-style filter, such as `info` or `ironpipe_server=debug`.
    pub filter: String,
    /// Whether to write one JSON object per line.
    pub json: bool,
}

impl LogConfig {
    /// Reads the configuration from the process environment.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_lookup(&|name| std::env::var(name).ok())
    }

    /// Reads the configuration from a lookup function, for tests and embedding.
    #[must_use]
    pub fn from_lookup(lookup: &dyn Fn(&str) -> Option<String>) -> Self {
        let cleaned = |name: &str| {
            lookup(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let filter = cleaned(LOG_LEVEL_ENV)
            .or_else(|| cleaned("RUST_LOG"))
            .unwrap_or_else(|| DEFAULT_LOG_FILTER.to_owned());
        let json = lookup(LOG_FORMAT_ENV)
            .map(|value| value.trim().to_ascii_lowercase())
            .is_some_and(|value| value == "json");
        Self { filter, json }
    }

    fn env_filter(&self) -> EnvFilter {
        EnvFilter::try_new(&self.filter).unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER))
    }
}

/// Installs the structured subscriber on standard error.
///
/// Calling it more than once is harmless: a subscriber that is already set stays
/// in place. An invalid level falls back to `info` without echoing the value.
pub fn init() {
    install(&LogConfig::from_env());
}

/// Installs a subscriber for an explicit configuration.
///
/// Errors from a subscriber already set by the process or a test are ignored.
pub fn install(config: &LogConfig) {
    let filter = config.env_filter();
    let result = if config.json {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .json()
            .with_writer(std::io::stderr)
            .try_init()
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(std::io::stderr().is_terminal())
            .with_writer(std::io::stderr)
            .try_init()
    };
    if result.is_err() {
        // A global subscriber was already installed; leave it alone and note it once.
        let _ = writeln!(
            std::io::stderr(),
            "warning: logging was already initialized; keeping the existing subscriber"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: std::collections::BTreeMap<String, String> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        move |name: &str| map.get(name).cloned()
    }

    #[test]
    fn defaults_to_info_text() {
        let config = LogConfig::from_lookup(&lookup(&[]));
        assert_eq!(config.filter, "info");
        assert!(!config.json);
    }

    #[test]
    fn ironpipe_level_wins_over_rust_log() {
        let config = LogConfig::from_lookup(&lookup(&[
            ("RUST_LOG", "trace"),
            ("IRONPIPE_LOG_LEVEL", "warn"),
        ]));
        assert_eq!(config.filter, "warn");
        assert!(!config.json);
    }

    #[test]
    fn rust_log_is_used_when_the_ironpipe_level_is_empty() {
        let config = LogConfig::from_lookup(&lookup(&[
            ("RUST_LOG", "ironpipe_server=debug"),
            ("IRONPIPE_LOG_LEVEL", "   "),
        ]));
        assert_eq!(config.filter, "ironpipe_server=debug");
    }

    #[test]
    fn json_format_is_opt_in() {
        let config = LogConfig::from_lookup(&lookup(&[("IRONPIPE_LOG_FORMAT", "JSON")]));
        assert!(config.json);
        let text = LogConfig::from_lookup(&lookup(&[("IRONPIPE_LOG_FORMAT", "text")]));
        assert!(!text.json);
    }

    #[test]
    fn an_invalid_filter_falls_back_to_info() {
        let config = LogConfig {
            filter: "not a valid[filter".to_owned(),
            json: false,
        };
        assert_eq!(config.env_filter().to_string(), "info");
    }
}
