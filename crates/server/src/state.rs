//! State shared by request handlers and services.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ironpipe_core::store::{SettingKey, SettingsStoreExt, Store, StoreError};
use ironpipe_core::{
    AgentWorkflowRunner, Clock, CredentialResolver, EngineError, NodeRegistry, ScriptEngine,
    SystemClock,
};
use ironpipe_engine::{Engine, EngineConfig, EngineDeps};
use ironpipe_script::QuickJsEngine;
use ironpipe_store::SqliteStore;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::agents::{
    AgentChange, AgentService, EngineWorkflowRunner, WhatsAppWebService, WhatsAppWebTransport,
};
use crate::auth::RateLimiter;
use crate::config::{Config, ConfigError, TIMEZONE_SETTING, parse_public_url};
use crate::secrets::{self, SecretService, SecretsError};

/// A failure while starting the server.
#[derive(Debug, thiserror::Error)]
pub enum StartupError {
    /// The configuration is invalid.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// A data directory, database, or key file operation failed.
    #[error("could not access {path}: {source}")]
    Io {
        /// The path involved.
        path: PathBuf,
        /// Why it failed.
        #[source]
        source: std::io::Error,
    },
    /// The database could not be opened.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The encryption key is missing, invalid, or does not match the database.
    #[error(transparent)]
    Secrets(#[from] SecretsError),
    /// The HTTP client could not be created.
    #[error("could not create the HTTP client: {0}")]
    Http(String),
    /// Interrupted runs could not be recovered.
    #[error(transparent)]
    Engine(#[from] EngineError),
}

/// Optional parts of state construction, for embedding and tests.
#[derive(Clone, Default)]
pub struct OpenOptions {
    /// The clock. Defaults to the system clock.
    pub clock: Option<Arc<dyn Clock>>,
    /// The encryption key from `IRONPIPE_KEY`. `None` means no environment key,
    /// so the key file is used.
    pub env_key: Option<String>,
    /// The store. Defaults to SQLite in `data_dir`.
    pub store: Option<Arc<dyn Store>>,
}

struct SetupInfo {
    code_required: bool,
    code: Option<Zeroizing<String>>,
}

impl std::fmt::Debug for SetupInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SetupInfo")
            .field("code_required", &self.code_required)
            .finish_non_exhaustive()
    }
}

/// The application state shared by request handlers and services.
#[derive(Clone)]
pub struct AppState {
    config: Arc<Config>,
    store: Arc<dyn Store>,
    #[allow(dead_code, reason = "used by the credentials API in task 16")]
    secrets: Arc<SecretService>,
    engine: Arc<Engine>,
    registry: Arc<NodeRegistry>,
    script: Arc<dyn ScriptEngine>,
    clock: Arc<dyn Clock>,
    http: reqwest::Client,
    limiter: Arc<RateLimiter>,
    setup: Arc<SetupInfo>,
    shutdown: CancellationToken,
    agents: AgentService,
    whatsapp_web: WhatsAppWebService,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState")
            .field("config", &self.config)
            .field("setup", &self.setup)
            .finish_non_exhaustive()
    }
}

impl AppState {
    /// Opens the stores, verifies the encryption key, and builds the engine.
    ///
    /// The encryption key is read from `IRONPIPE_KEY`, or else from the `0600` key
    /// file in `data_dir`, created on first start. The database and key file are
    /// restricted to the current user on Unix.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration is invalid, a file cannot be created or
    /// opened, or the encryption key does not match the database.
    pub async fn open(config: Config) -> Result<Self, StartupError> {
        let env_key = std::env::var("IRONPIPE_KEY").ok();
        Self::open_with(
            config,
            OpenOptions {
                env_key,
                ..OpenOptions::default()
            },
        )
        .await
    }

    /// Builds state from explicit parts, for tests and embedding.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration is invalid, a file cannot be created or
    /// opened, or the encryption key does not match the database.
    pub async fn open_with(mut config: Config, options: OpenOptions) -> Result<Self, StartupError> {
        config.validate()?;
        let clock = options
            .clock
            .unwrap_or_else(|| Arc::new(SystemClock) as Arc<dyn Clock>);

        let mut sqlite = false;
        let store: Arc<dyn Store> = match options.store {
            Some(store) => store,
            None => {
                prepare_data_dir(&config)?;
                let db_path = config.db_path();
                ensure_regular_or_missing(&db_path)?;
                create_private_file(&db_path)?;
                let opened = SqliteStore::open(&db_path).await?;
                restrict_existing(&db_path)?;
                sqlite = true;
                Arc::new(opened)
            }
        };

        // Settings saved through the configuration API take effect on restart.
        if let Some(raw) = store
            .get_typed(&SettingKey::<String>::new("public_url"))
            .await?
        {
            config.public_url = parse_public_url(&raw, "public_url")?;
        }
        if let Some(value) = store
            .get_typed(&SettingKey::<usize>::new("max_concurrent_runs"))
            .await?
        {
            config.max_concurrent_runs = value;
        }
        if let Some(value) = store
            .get_typed(&SettingKey::<u32>::new("run_retention_days"))
            .await?
        {
            config.run_retention_days = value;
        }
        config.validate()?;

        let secrets = Arc::new(
            SecretService::open(Arc::clone(&store), &config.data_dir, options.env_key).await?,
        );
        if sqlite {
            // The key check may have created the WAL file.
            restrict_database_files(&config)?;
        }

        let mut registry = NodeRegistry::new();
        ironpipe_nodes::register(&mut registry);
        ironpipe_ai::register(&mut registry);
        let registry = Arc::new(registry);

        let script: Arc<dyn ScriptEngine> = Arc::new(QuickJsEngine::new());
        let http = ironpipe_nodes::build_client(config.block_private_networks)
            .map_err(|error| StartupError::Http(error.to_string()))?;
        let credentials: Arc<dyn CredentialResolver> = Arc::clone(&secrets) as _;
        let engine = Arc::new(Engine::new(
            EngineDeps {
                clock: Arc::clone(&clock),
                store: Arc::clone(&store),
                script: Arc::clone(&script),
                registry: Arc::clone(&registry),
                credentials,
                http: http.clone(),
            },
            EngineConfig {
                max_concurrent_runs: config.max_concurrent_runs,
            },
        ));
        // Set before recovery: a recovered continuation may reach a Wait or Approval
        // step and create resume links before background services start.
        engine.set_public_url(config.public_url.as_str());

        engine.recover().await?;

        let setup = if config.is_local_bind() {
            SetupInfo {
                code_required: false,
                code: None,
            }
        } else {
            let bytes: [u8; 6] = rand::random();
            SetupInfo {
                code_required: true,
                code: Some(Zeroizing::new(hex::encode(bytes))),
            }
        };

        let agents = AgentService::new(
            Arc::clone(&store),
            Arc::clone(&secrets) as _,
            http.clone(),
            Arc::new(EngineWorkflowRunner::new(
                Arc::clone(&store),
                Arc::clone(&engine),
            )),
            Arc::clone(&clock),
        );

        Ok(Self {
            config: Arc::new(config),
            store,
            secrets,
            engine,
            registry,
            script,
            clock,
            http,
            limiter: Arc::new(RateLimiter::new()),
            setup: Arc::new(setup),
            shutdown: CancellationToken::new(),
            agents,
            whatsapp_web: WhatsAppWebService::new(None),
        })
    }

    /// Replaces the runner that agent workflow tools use.
    ///
    /// Exposed for tests that do not exercise the engine.
    #[doc(hidden)]
    #[must_use]
    pub fn with_agent_workflow_runner(mut self, runner: Arc<dyn AgentWorkflowRunner>) -> Self {
        self.agents = self.agents.with_runner(
            Arc::clone(&self.store),
            Arc::clone(&self.secrets) as _,
            self.http.clone(),
            runner,
            Arc::clone(&self.clock),
        );
        self
    }

    /// Replaces the connection to WhatsApp Web, before the services start.
    ///
    /// Exposed for tests, which must never connect to WhatsApp.
    #[doc(hidden)]
    #[must_use]
    pub fn with_whatsapp_web_transport(mut self, transport: Arc<dyn WhatsAppWebTransport>) -> Self {
        self.whatsapp_web = WhatsAppWebService::new(Some(transport));
        self
    }

    pub(crate) fn whatsapp_web(&self) -> &WhatsAppWebService {
        &self.whatsapp_web
    }

    /// Subscribes to agent changes, so services can reload.
    #[must_use]
    pub fn subscribe_agent_changes(&self) -> tokio::sync::broadcast::Receiver<AgentChange> {
        self.agents.subscribe()
    }

    pub(crate) fn agents(&self) -> &AgentService {
        &self.agents
    }

    /// A token cancelled when the server starts shutting down, so long-lived
    /// streams can end before graceful shutdown waits on them.
    pub(crate) fn shutdown_signal(&self) -> CancellationToken {
        self.shutdown.clone()
    }

    /// The configuration in use.
    #[must_use]
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The setup code printed when listening on a non-local address.
    ///
    /// This value is meant to be shown in the server's terminal, never logged as a
    /// secret or returned by an API route.
    #[must_use]
    pub fn setup_code(&self) -> Option<&str> {
        self.setup.code.as_deref().map(String::as_str)
    }

    /// Whether setup requires the code printed in the terminal.
    #[must_use]
    pub fn setup_code_required(&self) -> bool {
        self.setup.code_required
    }

    pub(crate) fn store(&self) -> &Arc<dyn Store> {
        &self.store
    }

    #[allow(dead_code, reason = "used by the credentials API in task 16")]
    pub(crate) fn secrets(&self) -> &Arc<SecretService> {
        &self.secrets
    }

    pub(crate) fn engine(&self) -> &Arc<Engine> {
        &self.engine
    }

    pub(crate) fn registry(&self) -> &Arc<NodeRegistry> {
        &self.registry
    }

    #[allow(
        dead_code,
        reason = "used by the expression preview route in a later task"
    )]
    pub(crate) fn script(&self) -> &Arc<dyn ScriptEngine> {
        &self.script
    }

    pub(crate) fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    #[allow(dead_code, reason = "used by credential tests in a later task")]
    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub(crate) fn limiter(&self) -> &Arc<RateLimiter> {
        &self.limiter
    }

    /// The workspace timezone from settings, or `UTC` before setup.
    pub(crate) async fn timezone(&self) -> Result<String, StoreError> {
        match self.store.get_setting(TIMEZONE_SETTING).await? {
            None => Ok("UTC".to_owned()),
            Some(serde_json::Value::String(timezone)) => Ok(timezone),
            Some(_) => Err(StoreError::Backend(
                "the timezone setting is not text".to_owned(),
            )),
        }
    }
}

fn prepare_data_dir(config: &Config) -> Result<(), StartupError> {
    secrets::ensure_private_dir(&config.data_dir).map_err(|source| StartupError::Io {
        path: config.data_dir.clone(),
        source,
    })?;
    Ok(())
}

fn io_error(path: &Path, source: std::io::Error) -> StartupError {
    StartupError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn ensure_regular_or_missing(path: &Path) -> Result<(), StartupError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_file() => Err(io_error(
            path,
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "it is not a regular file"),
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(path, error)),
    }
}

fn create_private_file(path: &Path) -> Result<(), StartupError> {
    secrets::create_private_file(path).map_err(|error| io_error(path, error))?;
    secrets::restrict_file(path).map_err(|error| io_error(path, error))?;
    Ok(())
}

fn restrict_existing(path: &Path) -> Result<(), StartupError> {
    match secrets::restrict_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(path, error)),
    }
}

fn restrict_database_files(config: &Config) -> Result<(), StartupError> {
    let db = config.db_path();
    restrict_existing(&db)?;
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = db.as_os_str().to_os_string();
        sidecar.push(suffix);
        restrict_existing(Path::new(&sidecar))?;
    }
    Ok(())
}
