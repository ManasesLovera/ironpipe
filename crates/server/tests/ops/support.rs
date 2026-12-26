//! Shared helpers for the operations integration tests.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode,
        header::{CONTENT_TYPE, ORIGIN, SET_COOKIE},
    },
};
use http_body_util::BodyExt;
use ironpipe_core::{
    RunId, Workflow,
    store::Store,
    testkit::{FakeClock, MemoryStore},
};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use ironpipe_store::SqliteStore;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

/// A valid 32-byte encryption key for in-memory tests.
pub const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

enum Backend {
    Memory,
    SqliteOwned,
    SqliteShared,
}

pub struct TestApp {
    _dir: Option<TempDir>,
    pub dir: PathBuf,
    pub state: AppState,
    pub clock: Arc<FakeClock>,
    pub config: Config,
    backend: Backend,
    memory: Option<Arc<MemoryStore>>,
    sqlite: Option<Arc<SqliteStore>>,
}

impl TestApp {
    /// An in-memory app. Store access is available through [`TestApp::memory_store`].
    pub async fn memory() -> Self {
        Self::build(Backend::Memory).await
    }

    /// A SQLite app whose database and key file are created privately by the server.
    /// Use [`TestApp::open_store`] to read the same database from the test.
    pub async fn sqlite() -> Self {
        Self::build(Backend::SqliteOwned).await
    }

    /// A SQLite app whose store handle stays available to the test.
    pub async fn sqlite_shared() -> Self {
        Self::build(Backend::SqliteShared).await
    }

    async fn build(backend: Backend) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let missing = path.join("ironpipe.toml");
        let config = Config::load_sources(
            ConfigOverrides {
                data_dir: Some(path.clone()),
                ..ConfigOverrides::default()
            },
            &|_| None,
            &missing,
            false,
        )
        .unwrap();
        let clock = Arc::new(FakeClock::default());
        let (store, memory, sqlite, env_key) = match backend {
            Backend::Memory => {
                let memory = Arc::new(MemoryStore::new());
                let store: Arc<dyn Store> = memory.clone();
                (Some(store), Some(memory), None, Some(TEST_KEY.to_owned()))
            }
            Backend::SqliteOwned => (None, None, None, None),
            Backend::SqliteShared => {
                let store = Arc::new(SqliteStore::open(config.db_path()).await.unwrap());
                let store_dyn: Arc<dyn Store> = store.clone();
                (Some(store_dyn), None, Some(store), None)
            }
        };
        let state = AppState::open_with(
            config.clone(),
            OpenOptions {
                clock: Some(clock.clone()),
                env_key,
                store,
            },
        )
        .await
        .unwrap();
        Self {
            _dir: Some(dir),
            dir: path,
            state,
            clock,
            config,
            backend,
            memory,
            sqlite,
        }
    }

    /// Opens an existing data directory the way the server binary does.
    pub async fn open_config(config: Config) -> Self {
        let clock = Arc::new(FakeClock::default());
        let state = AppState::open_with(
            config.clone(),
            OpenOptions {
                clock: Some(clock.clone()),
                env_key: None,
                store: None,
            },
        )
        .await
        .unwrap();
        Self {
            _dir: None,
            dir: config.data_dir.clone(),
            state,
            clock,
            config,
            backend: Backend::SqliteOwned,
            memory: None,
            sqlite: None,
        }
    }

    /// Takes ownership of the temporary data directory so it survives dropping the app.
    pub fn take_dir(&mut self) -> TempDir {
        self._dir.take().expect("data directory")
    }

    pub fn memory_store(&self) -> &Arc<MemoryStore> {
        self.memory.as_ref().expect("memory store")
    }

    pub fn sqlite_store(&self) -> &Arc<SqliteStore> {
        self.sqlite.as_ref().expect("shared sqlite store")
    }

    pub async fn open_store(&self) -> SqliteStore {
        SqliteStore::open(self.config.db_path()).await.unwrap()
    }

    pub fn app(&self) -> Router {
        app(self.state.clone())
    }

    pub fn origin(&self) -> String {
        self.config
            .public_url
            .as_str()
            .trim_end_matches('/')
            .to_owned()
    }

    pub fn call(&self, method: Method, path: &str) -> Call<'_> {
        Call {
            app: self,
            method,
            path: path.to_owned(),
            body: None,
            content_type: None,
            headers: Vec::new(),
        }
    }

    pub fn is_memory(&self) -> bool {
        matches!(self.backend, Backend::Memory)
    }

    pub async fn setup(&self) -> String {
        let response = self
            .call(Method::POST, "/api/setup")
            .json(json!({
                "full_name": "Ada Lovelace", "email": "ada@example.com", "password": "correct horse battery",
                "timezone": "UTC",
            }))
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::OK,
            "setup failed: {}",
            response.text
        );
        response.set_cookie_cookie().expect("session cookie")
    }

    pub async fn login(&self, password: &str) -> String {
        let response = self
            .call(Method::POST, "/api/login")
            .json(json!({ "password": password }))
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::OK,
            "login failed: {}",
            response.text
        );
        response.set_cookie_cookie().expect("session cookie")
    }

    pub async fn create_workflow(&self, cookie: &str, draft: &Workflow) -> String {
        let response = self
            .call(Method::POST, "/api/workflows")
            .session(cookie)
            .json(json!({ "draft": serde_json::to_value(draft).unwrap() }))
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::CREATED,
            "create failed: {}",
            response.text
        );
        response.json["id"]
            .as_str()
            .expect("workflow id")
            .to_owned()
    }

    pub async fn publish(&self, cookie: &str, id: &str, name: &str) -> String {
        let response = self
            .call(Method::POST, &format!("/api/workflows/{id}/publish"))
            .session(cookie)
            .json(json!({ "name": name, "description": "A test version" }))
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::OK,
            "publish failed: {}",
            response.text
        );
        response.json["id"].as_str().expect("version id").to_owned()
    }

    pub async fn run_draft(&self, cookie: &str, id: &str, input: Value) -> RunId {
        let body = match input {
            Value::Null => json!({}),
            other => json!({ "input": [{ "json": other }] }),
        };
        let response = self
            .call(Method::POST, &format!("/api/workflows/{id}/run"))
            .session(cookie)
            .json(body)
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::ACCEPTED,
            "run failed: {}",
            response.text
        );
        response.json["run_id"]
            .as_str()
            .expect("run id")
            .parse()
            .expect("valid run id")
    }

    pub async fn run_detail(&self, cookie: &str, run_id: RunId) -> Value {
        let response = self
            .call(Method::GET, &format!("/api/runs/{run_id}"))
            .cookie(cookie)
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::OK,
            "run detail failed: {}",
            response.text
        );
        response.json
    }

    pub fn db_path(&self) -> PathBuf {
        self.config.db_path()
    }

    pub fn key_path(&self) -> PathBuf {
        self.config.key_path()
    }

    pub fn data_dir(&self) -> &Path {
        &self.config.data_dir
    }

    /// Stops background work for apps that started a server task.
    pub async fn start_server(
        &self,
    ) -> (
        CancellationToken,
        tokio::task::JoinHandle<std::io::Result<()>>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let shutdown = CancellationToken::new();
        let handle = tokio::spawn(ironpipe_server::run(
            self.state.clone(),
            listener,
            shutdown.clone(),
        ));
        (shutdown, handle)
    }
}

pub struct Call<'a> {
    app: &'a TestApp,
    method: Method,
    path: String,
    body: Option<Vec<u8>>,
    content_type: Option<&'static str>,
    headers: Vec<(HeaderName, HeaderValue)>,
}

impl Call<'_> {
    pub fn json(mut self, body: Value) -> Self {
        self.body = Some(serde_json::to_vec(&body).unwrap());
        self.content_type = Some("application/json");
        self
    }

    pub fn cookie(self, cookie: &str) -> Self {
        self.header(
            HeaderName::from_static("cookie"),
            &format!("ironpipe_session={cookie}"),
        )
    }

    pub fn session(self, cookie: &str) -> Self {
        let origin = self.app.origin();
        self.cookie(cookie).origin(&origin)
    }

    pub fn origin(self, origin: &str) -> Self {
        self.header(ORIGIN, origin)
    }

    pub fn header(mut self, name: HeaderName, value: &str) -> Self {
        self.headers
            .push((name, HeaderValue::from_str(value).unwrap()));
        self
    }

    pub async fn send(self) -> TestResponse {
        let mut builder = Request::builder().method(self.method).uri(&self.path);
        if let Some(content_type) = self.content_type {
            builder = builder.header(CONTENT_TYPE, content_type);
        }
        for (name, value) in &self.headers {
            builder = builder.header(name.clone(), value.clone());
        }
        let request = builder
            .body(self.body.map(Body::from).unwrap_or_else(Body::empty))
            .unwrap();
        let response = self
            .app
            .app()
            .oneshot(request)
            .await
            .expect("the router responds");
        TestResponse::from_axum(response).await
    }
}

pub struct TestResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub text: String,
    pub json: Value,
}

impl TestResponse {
    async fn from_axum(response: axum::response::Response) -> Self {
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body collects")
            .to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let json = serde_json::from_str(&text).unwrap_or(Value::Null);
        Self {
            status,
            headers,
            text,
            json,
        }
    }

    pub fn set_cookie_cookie(&self) -> Option<String> {
        self.headers
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find_map(|cookie| {
                let pair = cookie.split(';').next()?.trim();
                let (name, value) = pair.split_once('=')?;
                (name == "ironpipe_session" && !value.is_empty()).then(|| value.to_owned())
            })
    }
}

/// Waits until `check` returns true, polling briefly.
pub async fn wait_for(mut check: impl FnMut() -> bool) {
    for _ in 0..10_000 {
        if check() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    panic!("condition was not reached in time");
}

/// A local HTTP endpoint that holds one request until released, for active-run tests.
pub struct HeldServer {
    pub url: String,
    started: Option<tokio::sync::oneshot::Receiver<()>>,
    release: Option<tokio::sync::oneshot::Sender<()>>,
}

impl HeldServer {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let Ok((socket, _)) = listener.accept().await else {
                return;
            };
            let _ = started_tx.send(());
            let _ = release_rx.await;
            let body = "{\"ok\":true}";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let mut remaining = response.as_bytes();
            while !remaining.is_empty() {
                if socket.writable().await.is_err() {
                    break;
                }
                match socket.try_write(remaining) {
                    Ok(written) => remaining = &remaining[written..],
                    Err(_) => break,
                }
            }
        });
        Self {
            url: format!("http://{addr}/hold"),
            started: Some(started_rx),
            release: Some(release_tx),
        }
    }

    pub async fn wait_started(&mut self) {
        if let Some(started) = self.started.take() {
            let _ = started.await;
        }
    }

    pub fn release(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
    }
}

/// A manual trigger feeding a Set step that writes `greeting` from `value`.
pub fn set_workflow(name: &str, value: &str) -> Workflow {
    use ironpipe_core::{NodeSpec, testkit::WorkflowBuilder};
    WorkflowBuilder::new(name)
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(NodeSpec::new("set", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [{ "path": "greeting", "type": "string", "value": value }]
        })))
        .edge("start", "set")
        .build()
}

/// A manual trigger calling an HTTP endpoint.
pub fn http_workflow(name: &str, url: &str) -> Workflow {
    use ironpipe_core::{NodeSpec, testkit::WorkflowBuilder};
    WorkflowBuilder::new(name)
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(NodeSpec::new("call", "action.http").with_params(json!({
            "method": "GET",
            "url": url
        })))
        .edge("start", "call")
        .build()
}

/// A manual workflow with one Wait step that suspends for `duration_ms`.
pub fn wait_workflow(name: &str, duration_ms: u64) -> Workflow {
    use ironpipe_core::{NodeSpec, testkit::WorkflowBuilder};
    WorkflowBuilder::new(name)
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(NodeSpec::new("wait", "logic.wait").with_params(json!({
            "mode": "duration",
            "duration_ms": duration_ms
        })))
        .spec(NodeSpec::new("after", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [{ "path": "branch", "type": "string", "value": "resumed" }]
        })))
        .edge("start", "wait")
        .edge("wait", "after")
        .build()
}
