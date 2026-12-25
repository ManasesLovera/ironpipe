//! Server configuration, its precedence, and its validation.
//!
//! Values are taken from, in order: command-line flags, `IRONPIPE_*` environment
//! variables, `ironpipe.toml`, and defaults. Unknown keys in the file and invalid
//! values are rejected before the server starts.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::Deserialize;
use url::Url;

/// Default listen address.
pub(crate) const DEFAULT_LISTEN: &str = "127.0.0.1:7878";
/// Default public URL.
pub(crate) const DEFAULT_PUBLIC_URL: &str = "http://localhost:7878";
/// Default number of runs that execute at once.
pub(crate) const DEFAULT_MAX_CONCURRENT_RUNS: usize = 20;
/// Default number of days finished runs are kept.
pub(crate) const DEFAULT_RUN_RETENTION_DAYS: u32 = 30;
/// Default largest request body.
pub(crate) const DEFAULT_MAX_BODY_BYTES: usize = 5 * 1024 * 1024;
/// Whether workflows may call private addresses by default.
pub(crate) const DEFAULT_BLOCK_PRIVATE_NETWORKS: bool = false;
/// Smallest accepted request body limit.
pub(crate) const MIN_BODY_BYTES: usize = 1024;
/// Largest accepted request body limit.
pub(crate) const MAX_BODY_BYTES: usize = 100 * 1024 * 1024;
/// Largest accepted concurrency.
pub(crate) const MAX_CONCURRENT_RUNS_LIMIT: usize = 1000;
/// Largest accepted retention period in days.
pub(crate) const MAX_RUN_RETENTION_DAYS: u32 = 3650;
/// Setting key that stores the workspace timezone.
pub(crate) const TIMEZONE_SETTING: &str = "timezone";
/// Database file name inside the data directory.
pub(crate) const DATABASE_FILE_NAME: &str = "ironpipe.db";
/// Key file name inside the data directory.
pub(crate) const KEY_FILE_NAME: &str = "key";

/// A configuration loading problem.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// A configuration file could not be read.
    #[error("could not read the configuration file {path}: {source}")]
    Read {
        /// The file that failed.
        path: PathBuf,
        /// Why reading failed.
        #[source]
        source: std::io::Error,
    },
    /// A configuration file is not valid TOML or has unknown keys.
    #[error("invalid configuration file {path}: {message}")]
    Parse {
        /// The file that failed.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// A value is invalid.
    #[error("invalid configuration for {key}: {message}")]
    Invalid {
        /// The key or environment variable name.
        key: String,
        /// What is wrong.
        message: String,
    },
    /// No data directory was configured or found.
    #[error("could not determine a data directory; set data_dir, IRONPIPE_DATA_DIR, or --data-dir")]
    NoDataDir,
}

/// Settings that override the environment and configuration file.
///
/// Each `Some` value comes from a command-line flag and wins over every other source.
#[derive(Debug, Clone, Default)]
pub struct ConfigOverrides {
    /// Path to the configuration file instead of `ironpipe.toml`.
    pub config_file: Option<PathBuf>,
    /// Address to listen on.
    pub listen: Option<SocketAddr>,
    /// Public URL of the server.
    pub public_url: Option<String>,
    /// Directory for the database, key, and other data.
    pub data_dir: Option<PathBuf>,
    /// Runs that execute at once.
    pub max_concurrent_runs: Option<usize>,
    /// Days finished runs are kept.
    pub run_retention_days: Option<u32>,
    /// Largest accepted request body in bytes.
    pub max_body_bytes: Option<usize>,
    /// Whether workflows may not call private network addresses.
    pub block_private_networks: Option<bool>,
}

/// The resolved server configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// Address the server listens on.
    pub listen: SocketAddr,
    /// Public URL used for cookies, redirects, and origin checks.
    pub public_url: Url,
    /// Directory for the database, key, and other data.
    pub data_dir: PathBuf,
    /// Runs that execute at once.
    pub max_concurrent_runs: usize,
    /// Days finished runs are kept.
    pub run_retention_days: u32,
    /// Largest accepted request body in bytes.
    pub max_body_bytes: usize,
    /// Whether workflows may not call private network addresses.
    pub block_private_networks: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    listen: Option<String>,
    public_url: Option<String>,
    data_dir: Option<PathBuf>,
    max_concurrent_runs: Option<usize>,
    run_retention_days: Option<u32>,
    max_body_bytes: Option<usize>,
    http: Option<HttpSection>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HttpSection {
    block_private_networks: Option<bool>,
}

impl Config {
    /// Loads the configuration from flags, `IRONPIPE_*` variables, `ironpipe.toml`,
    /// and defaults.
    ///
    /// # Errors
    ///
    /// Returns an error if a source cannot be read, contains an unknown key, or has an
    /// invalid value.
    pub fn load(overrides: ConfigOverrides) -> Result<Self, ConfigError> {
        let explicit = overrides.config_file.clone();
        let path = explicit
            .clone()
            .unwrap_or_else(|| PathBuf::from("ironpipe.toml"));
        let env = |name: &str| std::env::var(name).ok();
        Self::load_sources(overrides, &env, &path, explicit.is_some())
    }

    /// Loads the configuration from explicit sources, for tests and embedding.
    ///
    /// `env` is called with each `IRONPIPE_*` name and returns its value, if set. A
    /// missing `config_path` is ignored unless `require_file` is true.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or parsed, or if any value is invalid.
    pub fn load_sources(
        overrides: ConfigOverrides,
        env: &dyn Fn(&str) -> Option<String>,
        config_path: &Path,
        require_file: bool,
    ) -> Result<Self, ConfigError> {
        let file = match std::fs::read_to_string(config_path) {
            Ok(text) => {
                let parsed: FileConfig =
                    toml::from_str(&text).map_err(|error| ConfigError::Parse {
                        path: config_path.to_path_buf(),
                        message: error.to_string(),
                    })?;
                parsed
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !require_file => {
                FileConfig::default()
            }
            Err(error) => {
                return Err(ConfigError::Read {
                    path: config_path.to_path_buf(),
                    source: error,
                });
            }
        };

        let listen = match overrides.listen {
            Some(listen) => listen,
            None => match env_value(env, "IRONPIPE_LISTEN") {
                Some(raw) => parse_listen(&raw, "IRONPIPE_LISTEN")?,
                None => match file.listen {
                    Some(raw) => parse_listen(&raw, "listen")?,
                    None => parse_listen(DEFAULT_LISTEN, "listen")?,
                },
            },
        };

        let public_url = match overrides.public_url {
            Some(raw) => parse_public_url(&raw, "--public-url")?,
            None => match env_value(env, "IRONPIPE_PUBLIC_URL") {
                Some(raw) => parse_public_url(&raw, "IRONPIPE_PUBLIC_URL")?,
                None => match file.public_url {
                    Some(raw) => parse_public_url(&raw, "public_url")?,
                    None => parse_public_url(DEFAULT_PUBLIC_URL, "public_url")?,
                },
            },
        };

        let data_dir = match overrides.data_dir {
            Some(dir) => dir,
            None => match env_value(env, "IRONPIPE_DATA_DIR") {
                Some(raw) => PathBuf::from(raw),
                None => match file.data_dir {
                    Some(dir) => dir,
                    None => platform_data_dir().ok_or(ConfigError::NoDataDir)?,
                },
            },
        };

        let max_concurrent_runs = match overrides.max_concurrent_runs {
            Some(value) => value,
            None => match env_value(env, "IRONPIPE_MAX_CONCURRENT_RUNS") {
                Some(raw) => parse_usize(&raw, "IRONPIPE_MAX_CONCURRENT_RUNS")?,
                None => file
                    .max_concurrent_runs
                    .unwrap_or(DEFAULT_MAX_CONCURRENT_RUNS),
            },
        };

        let run_retention_days = match overrides.run_retention_days {
            Some(value) => value,
            None => match env_value(env, "IRONPIPE_RUN_RETENTION_DAYS") {
                Some(raw) => parse_u32(&raw, "IRONPIPE_RUN_RETENTION_DAYS")?,
                None => file
                    .run_retention_days
                    .unwrap_or(DEFAULT_RUN_RETENTION_DAYS),
            },
        };

        let max_body_bytes = match overrides.max_body_bytes {
            Some(value) => value,
            None => match env_value(env, "IRONPIPE_MAX_BODY_BYTES") {
                Some(raw) => parse_usize(&raw, "IRONPIPE_MAX_BODY_BYTES")?,
                None => file.max_body_bytes.unwrap_or(DEFAULT_MAX_BODY_BYTES),
            },
        };

        let block_private_networks = match overrides.block_private_networks {
            Some(value) => value,
            None => match env_value(env, "IRONPIPE_HTTP_BLOCK_PRIVATE_NETWORKS") {
                Some(raw) => parse_bool(&raw, "IRONPIPE_HTTP_BLOCK_PRIVATE_NETWORKS")?,
                None => file
                    .http
                    .and_then(|http| http.block_private_networks)
                    .unwrap_or(DEFAULT_BLOCK_PRIVATE_NETWORKS),
            },
        };

        let config = Self {
            listen,
            public_url,
            data_dir,
            max_concurrent_runs,
            run_retention_days,
            max_body_bytes,
            block_private_networks,
        };
        config.validate()?;
        Ok(config)
    }

    /// Checks every value, including after the fields were changed directly.
    ///
    /// # Errors
    ///
    /// Returns an error naming the first invalid value.
    pub fn validate(&self) -> Result<(), ConfigError> {
        validate_public_url(&self.public_url, "public_url")?;
        if self.data_dir.as_os_str().is_empty() {
            return Err(ConfigError::Invalid {
                key: "data_dir".to_owned(),
                message: "must not be empty".to_owned(),
            });
        }
        if !(1..=MAX_CONCURRENT_RUNS_LIMIT).contains(&self.max_concurrent_runs) {
            return Err(ConfigError::Invalid {
                key: "max_concurrent_runs".to_owned(),
                message: format!("must be between 1 and {MAX_CONCURRENT_RUNS_LIMIT}"),
            });
        }
        if self.run_retention_days == 0 || self.run_retention_days > MAX_RUN_RETENTION_DAYS {
            return Err(ConfigError::Invalid {
                key: "run_retention_days".to_owned(),
                message: format!("must be between 1 and {MAX_RUN_RETENTION_DAYS}"),
            });
        }
        if !(MIN_BODY_BYTES..=MAX_BODY_BYTES).contains(&self.max_body_bytes) {
            return Err(ConfigError::Invalid {
                key: "max_body_bytes".to_owned(),
                message: format!("must be between {MIN_BODY_BYTES} and {MAX_BODY_BYTES} bytes"),
            });
        }
        Ok(())
    }

    /// Whether the listen address is only reachable from this machine.
    #[must_use]
    pub fn is_local_bind(&self) -> bool {
        self.listen.ip().is_loopback()
    }

    /// Whether session cookies must carry the `Secure` attribute.
    #[must_use]
    pub fn cookie_secure(&self) -> bool {
        self.public_url.scheme() == "https"
    }

    /// Path of the SQLite database inside [`Config::data_dir`].
    #[must_use]
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join(DATABASE_FILE_NAME)
    }

    /// Path of the encryption key file inside [`Config::data_dir`].
    #[must_use]
    pub fn key_path(&self) -> PathBuf {
        self.data_dir.join(KEY_FILE_NAME)
    }
}

fn env_value(env: &dyn Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    env(name)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn platform_data_dir() -> Option<PathBuf> {
    ProjectDirs::from("", "", "ironpipe").map(|dirs| dirs.data_dir().to_path_buf())
}

fn validate_public_url(url: &Url, key: &str) -> Result<(), ConfigError> {
    let invalid = |message: &str| ConfigError::Invalid {
        key: key.to_owned(),
        message: message.to_owned(),
    };
    if !matches!(url.scheme(), "http" | "https") {
        return Err(invalid("must start with http:// or https://"));
    }
    if url.host_str().is_none() {
        return Err(invalid("must include a host name"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid("must not include a user name or password"));
    }
    if url.path() != "/" && !url.path().is_empty() {
        return Err(invalid("must not include a path"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(invalid("must not include a query or fragment"));
    }
    Ok(())
}

fn parse_listen(raw: &str, key: &str) -> Result<SocketAddr, ConfigError> {
    raw.trim().parse().map_err(|_| ConfigError::Invalid {
        key: key.to_owned(),
        message: format!("expected an address like 127.0.0.1:7878, got {raw:?}"),
    })
}

pub(crate) fn parse_public_url(raw: &str, key: &str) -> Result<Url, ConfigError> {
    let url = Url::parse(raw.trim()).map_err(|_| ConfigError::Invalid {
        key: key.to_owned(),
        message: format!("expected a URL like http://localhost:7878, got {raw:?}"),
    })?;
    validate_public_url(&url, key)?;
    Ok(url)
}

fn parse_usize(raw: &str, key: &str) -> Result<usize, ConfigError> {
    raw.trim().parse().map_err(|_| ConfigError::Invalid {
        key: key.to_owned(),
        message: format!("expected a whole number, got {raw:?}"),
    })
}

fn parse_u32(raw: &str, key: &str) -> Result<u32, ConfigError> {
    raw.trim().parse().map_err(|_| ConfigError::Invalid {
        key: key.to_owned(),
        message: format!("expected a whole number, got {raw:?}"),
    })
}

fn parse_bool(raw: &str, key: &str) -> Result<bool, ConfigError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(ConfigError::Invalid {
            key: key.to_owned(),
            message: format!("expected true or false, got {raw:?}"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn env_from(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: BTreeMap<String, String> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        move |name: &str| map.get(name).cloned()
    }

    fn data_dir() -> PathBuf {
        PathBuf::from("/tmp/ironpipe-test-data")
    }

    #[test]
    fn defaults_apply_without_files_or_env() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load_sources(
            ConfigOverrides {
                data_dir: Some(dir.path().to_path_buf()),
                ..ConfigOverrides::default()
            },
            &|_| None,
            &dir.path().join("missing.toml"),
            false,
        )
        .unwrap();
        assert_eq!(config.listen, "127.0.0.1:7878".parse().unwrap());
        assert_eq!(config.public_url.as_str(), "http://localhost:7878/");
        assert_eq!(config.data_dir, dir.path());
        assert_eq!(config.max_concurrent_runs, 20);
        assert_eq!(config.run_retention_days, 30);
        assert_eq!(config.max_body_bytes, 5 * 1024 * 1024);
        assert!(!config.block_private_networks);
        assert!(config.is_local_bind());
        assert!(!config.cookie_secure());
    }

    #[test]
    fn precedence_is_flags_then_env_then_file_then_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("ironpipe.toml");
        std::fs::write(
            &file_path,
            r#"
listen = "127.0.0.1:3001"
public_url = "https://file.example.com"
data_dir = "/file"
max_concurrent_runs = 12
run_retention_days = 9
max_body_bytes = 2048

[http]
block_private_networks = true
"#,
        )
        .unwrap();
        let env = env_from(&[
            ("IRONPIPE_LISTEN", "127.0.0.1:3002"),
            ("IRONPIPE_PUBLIC_URL", "http://env.example.com:3002"),
            ("IRONPIPE_DATA_DIR", "/env"),
            ("IRONPIPE_MAX_CONCURRENT_RUNS", "8"),
            ("IRONPIPE_RUN_RETENTION_DAYS", "7"),
            ("IRONPIPE_MAX_BODY_BYTES", "4096"),
            ("IRONPIPE_HTTP_BLOCK_PRIVATE_NETWORKS", "false"),
        ]);
        let from_file =
            Config::load_sources(ConfigOverrides::default(), &env_from(&[]), &file_path, true)
                .unwrap();
        assert_eq!(from_file.listen.port(), 3001);
        assert_eq!(from_file.public_url.as_str(), "https://file.example.com/");
        assert_eq!(from_file.data_dir, PathBuf::from("/file"));
        assert_eq!(from_file.max_concurrent_runs, 12);
        assert_eq!(from_file.run_retention_days, 9);
        assert_eq!(from_file.max_body_bytes, 2048);
        assert!(from_file.block_private_networks);
        assert!(from_file.cookie_secure());

        let from_env =
            Config::load_sources(ConfigOverrides::default(), &env, &file_path, true).unwrap();
        assert_eq!(from_env.listen.port(), 3002);
        assert_eq!(from_env.public_url.as_str(), "http://env.example.com:3002/");
        assert_eq!(from_env.data_dir, PathBuf::from("/env"));
        assert_eq!(from_env.max_concurrent_runs, 8);
        assert_eq!(from_env.run_retention_days, 7);
        assert_eq!(from_env.max_body_bytes, 4096);
        assert!(!from_env.block_private_networks);

        let from_flags = Config::load_sources(
            ConfigOverrides {
                listen: Some("0.0.0.0:9999".parse().unwrap()),
                public_url: Some("https://flags.example.com".to_owned()),
                data_dir: Some(data_dir()),
                max_concurrent_runs: Some(3),
                run_retention_days: Some(2),
                max_body_bytes: Some(1024),
                block_private_networks: Some(true),
                ..ConfigOverrides::default()
            },
            &env,
            &file_path,
            true,
        )
        .unwrap();
        assert_eq!(from_flags.listen, "0.0.0.0:9999".parse().unwrap());
        assert_eq!(from_flags.public_url.as_str(), "https://flags.example.com/");
        assert_eq!(from_flags.data_dir, data_dir());
        assert_eq!(from_flags.max_concurrent_runs, 3);
        assert_eq!(from_flags.run_retention_days, 2);
        assert_eq!(from_flags.max_body_bytes, 1024);
        assert!(from_flags.block_private_networks);
        assert!(!from_flags.is_local_bind());
        assert!(from_flags.cookie_secure());
    }

    #[test]
    fn invalid_values_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.toml");
        let base = || ConfigOverrides {
            data_dir: Some(dir.path().to_path_buf()),
            ..ConfigOverrides::default()
        };
        let error = Config::load_sources(
            ConfigOverrides {
                listen: Some("127.0.0.1:7878".parse().unwrap()),
                max_concurrent_runs: Some(0),
                ..base()
            },
            &|_| None,
            &path,
            false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("max_concurrent_runs"));

        let error = Config::load_sources(
            ConfigOverrides {
                run_retention_days: Some(0),
                ..base()
            },
            &|_| None,
            &path,
            false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("run_retention_days"));

        let error = Config::load_sources(
            ConfigOverrides {
                max_body_bytes: Some(10),
                ..base()
            },
            &|_| None,
            &path,
            false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("max_body_bytes"));

        let error = Config::load_sources(
            ConfigOverrides {
                public_url: Some("ftp://example.com".to_owned()),
                ..base()
            },
            &|_| None,
            &path,
            false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("http://"));

        let error = Config::load_sources(
            ConfigOverrides {
                public_url: Some("https://user:pass@example.com".to_owned()),
                ..base()
            },
            &|_| None,
            &path,
            false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("user name"));

        let error = Config::load_sources(
            ConfigOverrides {
                public_url: Some("http://example.com/path".to_owned()),
                ..base()
            },
            &|_| None,
            &path,
            false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("path"));

        let error = Config::load_sources(
            base(),
            &env_from(&[("IRONPIPE_LISTEN", "not-an-address")]),
            &path,
            false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("IRONPIPE_LISTEN"));

        let error = Config::load_sources(
            base(),
            &env_from(&[("IRONPIPE_HTTP_BLOCK_PRIVATE_NETWORKS", "maybe")]),
            &path,
            false,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("IRONPIPE_HTTP_BLOCK_PRIVATE_NETWORKS")
        );
    }

    #[test]
    fn unknown_file_keys_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ironpipe.toml");
        std::fs::write(&path, "listen = \"127.0.0.1:7878\"\nmystery = 1\n").unwrap();
        let error = Config::load_sources(
            ConfigOverrides {
                data_dir: Some(dir.path().to_path_buf()),
                ..ConfigOverrides::default()
            },
            &|_| None,
            &path,
            true,
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("invalid configuration file"), "{message}");
        assert!(message.contains("mystery"), "{message}");

        std::fs::write(&path, "[http]\nmystery = true\n").unwrap();
        let error = Config::load_sources(
            ConfigOverrides {
                data_dir: Some(dir.path().to_path_buf()),
                ..ConfigOverrides::default()
            },
            &|_| None,
            &path,
            true,
        )
        .unwrap_err();
        assert!(error.to_string().contains("mystery"));
    }

    #[test]
    fn an_explicit_missing_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let error = Config::load_sources(
            ConfigOverrides {
                data_dir: Some(dir.path().to_path_buf()),
                ..ConfigOverrides::default()
            },
            &|_| None,
            &dir.path().join("absent.toml"),
            true,
        )
        .unwrap_err();
        assert!(matches!(error, ConfigError::Read { .. }));
    }

    #[test]
    fn env_whitespace_is_trimmed_and_empty_is_unset() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load_sources(
            ConfigOverrides {
                data_dir: Some(dir.path().to_path_buf()),
                ..ConfigOverrides::default()
            },
            &env_from(&[
                ("IRONPIPE_LISTEN", " 127.0.0.1:4567 "),
                ("IRONPIPE_PUBLIC_URL", ""),
            ]),
            &dir.path().join("missing.toml"),
            false,
        )
        .unwrap();
        assert_eq!(config.listen.port(), 4567);
        assert_eq!(config.public_url.as_str(), "http://localhost:7878/");
    }
}
