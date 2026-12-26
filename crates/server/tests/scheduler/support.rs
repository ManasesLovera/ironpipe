//! Shared harness for the scheduler integration tests: an in-memory server, a
//! recording fake clock, and helpers for the workflows API.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode,
        header::{CONTENT_TYPE, ORIGIN, SET_COOKIE},
    },
    response::Response,
};
use chrono::{DateTime, Utc};
use http_body_util::BodyExt;
use ironpipe_core::{
    Clock, RunId, RunStatus, WorkflowId,
    store::{RunState, RunStore, ScheduleStore, Store, WorkflowStore},
    testkit::{FakeClock, MemoryStore},
};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

/// A valid 32-byte encryption key for tests.
pub const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

/// Publish notifications are process-wide, so the idle measurement takes this lock
/// for itself. Other tests share it and run in parallel.
static TEST_LOCK: RwLock<()> = RwLock::new(());

/// Keeps the test lock until the app is dropped.
pub enum TestGuard {
    Shared(RwLockReadGuard<'static, ()>),
    Exclusive(RwLockWriteGuard<'static, ()>),
}

/// A fake clock that counts how often the scheduler sleeps.
#[derive(Debug)]
pub struct CountingClock {
    inner: Arc<FakeClock>,
    sleeps: AtomicUsize,
}

impl CountingClock {
    pub fn sleeps(&self) -> usize {
        self.sleeps.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl Clock for CountingClock {
    fn now(&self) -> DateTime<Utc> {
        self.inner.now()
    }

    async fn sleep_until(&self, deadline: DateTime<Utc>) {
        self.sleeps.fetch_add(1, Ordering::SeqCst);
        self.inner.sleep_until(deadline).await;
    }
}

/// A server under test over an in-memory store and a fake clock.
pub struct TestApp {
    _guard: TestGuard,
    _dir: TempDir,
    pub dir: PathBuf,
    pub state: AppState,
    pub store: Arc<MemoryStore>,
    store_handle: Arc<dyn Store>,
    pub fake: Arc<FakeClock>,
    pub clock: Arc<CountingClock>,
    pub config: Config,
    shutdown: CancellationToken,
    server: Option<JoinHandle<std::io::Result<()>>>,
    addr: std::net::SocketAddr,
}

impl TestApp {
    pub async fn new() -> Self {
        Self::new_at(DateTime::from_timestamp(1_767_225_600, 0).unwrap()).await
    }

    pub async fn new_at(start: DateTime<Utc>) -> Self {
        let guard = TestGuard::Shared(
            TEST_LOCK
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        Self::new_with_guard(start, guard).await
    }

    /// Starts an app that no other test runs alongside, for idle measurements.
    pub async fn new_at_exclusive(start: DateTime<Utc>) -> Self {
        let guard = TestGuard::Exclusive(
            TEST_LOCK
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        Self::new_with_guard(start, guard).await
    }

    /// Starts an app over a custom store that wraps `inner`, for failure tests.
    pub async fn new_with_custom_store(
        start: DateTime<Utc>,
        inner: Arc<MemoryStore>,
        handle: Arc<dyn Store>,
    ) -> Self {
        let guard = TestGuard::Shared(
            TEST_LOCK
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        Self::new_with_parts(start, guard, inner, handle).await
    }

    async fn new_with_guard(start: DateTime<Utc>, guard: TestGuard) -> Self {
        let inner = Arc::new(MemoryStore::new());
        let handle = Arc::clone(&inner) as Arc<dyn Store>;
        Self::new_with_parts(start, guard, inner, handle).await
    }

    async fn new_with_parts(
        start: DateTime<Utc>,
        guard: TestGuard,
        store: Arc<MemoryStore>,
        store_handle: Arc<dyn Store>,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let config = config_from(&path);
        let fake = Arc::new(FakeClock::new(start));
        let clock = Arc::new(CountingClock {
            inner: Arc::clone(&fake),
            sleeps: AtomicUsize::new(0),
        });
        let state = open_state(&config, &clock, &store_handle).await;
        let mut app = Self {
            _guard: guard,
            _dir: dir,
            dir: path,
            state,
            store,
            store_handle,
            fake,
            clock,
            config,
            shutdown: CancellationToken::new(),
            server: None,
            addr: "127.0.0.1:0".parse().unwrap(),
        };
        app.start_server().await;
        app
    }

    async fn start_server(&mut self) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        self.addr = listener.local_addr().unwrap();
        self.shutdown = CancellationToken::new();
        self.server = Some(tokio::spawn(ironpipe_server::run(
            self.state.clone(),
            listener,
            self.shutdown.clone(),
        )));
    }

    pub async fn stop(&mut self) {
        self.shutdown.cancel();
        if let Some(handle) = self.server.take() {
            tokio::time::timeout(Duration::from_secs(5), handle)
                .await
                .expect("the server stops")
                .expect("the server task")
                .expect("the server result");
        }
    }

    /// Stops the server and starts a new one over the same store and clock.
    pub async fn restart(&mut self) {
        self.stop().await;
        self.state = open_state(&self.config, &self.clock, &self.store_handle).await;
        self.start_server().await;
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

    pub async fn get(&self, path: &str) -> TestResponse {
        self.call(Method::GET, path).send().await
    }

    /// Signs the owner up and returns the session cookie.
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

    /// Logs in at the current fake-clock time and returns a new session cookie.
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

    pub async fn create_workflow(&self, cookie: &str, draft: Value) -> String {
        let response = self
            .call(Method::POST, "/api/workflows")
            .session(cookie)
            .json(json!({ "draft": draft }))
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

    pub async fn save_draft(&self, cookie: &str, id: &str, revision: u64, draft: Value) -> u64 {
        let response = self
            .call(Method::PUT, &format!("/api/workflows/{id}"))
            .session(cookie)
            .json(json!({ "revision": revision, "draft": draft }))
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::OK,
            "save failed: {}",
            response.text
        );
        response.json["revision"].as_u64().expect("revision")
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

    pub async fn unpublish(&self, cookie: &str, id: &str) {
        let response = self
            .call(Method::POST, &format!("/api/workflows/{id}/unpublish"))
            .session(cookie)
            .send()
            .await;
        assert_eq!(response.status, StatusCode::NO_CONTENT);
    }

    /// Creates and publishes a workflow with one schedule trigger.
    pub async fn publish_schedule(&self, cookie: &str, draft: Value) -> WorkflowId {
        let id = self.create_workflow(cookie, draft).await;
        self.publish(cookie, &id, "v1").await;
        id.parse().expect("workflow id")
    }

    pub async fn runs(&self, workflow_id: WorkflowId) -> Vec<ironpipe_core::store::RunSummary> {
        self.store
            .list_runs(&ironpipe_core::store::RunFilter {
                workflow_id: Some(workflow_id),
                limit: 500,
                ..ironpipe_core::store::RunFilter::default()
            })
            .await
            .unwrap()
            .runs
    }

    /// Waits until the workflow has at least `count` runs and returns them.
    pub async fn wait_for_runs(
        &self,
        workflow_id: WorkflowId,
        count: usize,
    ) -> Vec<ironpipe_core::store::RunSummary> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let runs = self.runs(workflow_id).await;
                if runs.len() >= count {
                    return runs;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the scheduled runs start")
    }

    pub async fn load_run(&self, run_id: RunId) -> RunState {
        self.store.load_run(run_id).await.unwrap().unwrap()
    }

    pub async fn wait_terminal(&self, run_id: RunId) -> RunState {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let state = self.load_run(run_id).await;
                if state.run.status.is_terminal() {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the run ends")
    }

    pub async fn last_fired(
        &self,
        workflow_id: WorkflowId,
        node_id: &str,
    ) -> Option<DateTime<Utc>> {
        self.store.last_fired(workflow_id, node_id).await.unwrap()
    }

    /// A short pause so the scheduler can react to a publish change or settle.
    pub async fn settle(&self) {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    pub fn listener_addr(&self) -> std::net::SocketAddr {
        self.addr
    }

    /// Moves the fake clock to `target`, forwards or backwards.
    pub fn advance_to(&self, target: DateTime<Utc>) {
        let now = self.fake.now();
        if target >= now {
            self.fake
                .advance((target - now).to_std().expect("non-negative time"));
        } else {
            self.fake.set(target);
        }
    }

    pub async fn wait_for_last_fired(
        &self,
        workflow_id: WorkflowId,
        node_id: &str,
        expected: DateTime<Utc>,
    ) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if self.last_fired(workflow_id, node_id).await == Some(expected) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the scheduler saves the fire time");
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

async fn open_state(
    config: &Config,
    clock: &Arc<CountingClock>,
    store: &Arc<dyn Store>,
) -> AppState {
    AppState::open_with(
        config.clone(),
        OpenOptions {
            clock: Some(Arc::clone(clock) as Arc<dyn Clock>),
            env_key: Some(TEST_KEY.to_owned()),
            store: Some(Arc::clone(store)),
        },
    )
    .await
    .unwrap()
}

pub fn config_from(dir: &Path) -> Config {
    let overrides = ConfigOverrides {
        data_dir: Some(dir.to_path_buf()),
        ..ConfigOverrides::default()
    };
    let missing = dir.join("ironpipe.toml");
    Config::load_sources(overrides, &|_| None, &missing, false).unwrap()
}

/// A valid workflow with one schedule trigger and no other steps.
pub fn schedule_workflow(name: &str, timezone: &str, params: Value) -> Value {
    json!({
        "format": 1,
        "name": name,
        "settings": {
            "timezone": timezone,
            "timeout_ms": 300_000,
            "error_workflow": null,
            "save_runs": "all",
        },
        "nodes": [
            {
                "id": "schedule",
                "type": "trigger.schedule",
                "type_version": 1,
                "name": "Schedule",
                "position": { "x": 0.0, "y": 0.0 },
                "params": params,
            },
        ],
        "edges": [],
    })
}

/// The fire time recorded in a trigger step's output, if any.
pub fn scheduled_at(state: &RunState) -> Option<DateTime<Utc>> {
    let step = state.steps.iter().find(|step| step.node_id == "schedule")?;
    let output = step.output.as_ref()?;
    let item = output.get("main")?.first()?;
    let raw = item.json.get("scheduled_at")?.as_str()?;
    raw.parse().ok()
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

    /// Sets the session cookie and the matching Origin header.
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
    async fn from_axum(response: Response) -> Self {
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

    pub fn error_code(&self) -> &str {
        self.json["error"]["code"].as_str().unwrap_or("")
    }

    pub fn issue_paths(&self) -> Vec<String> {
        self.json["error"]["issues"]
            .as_array()
            .map(|issues| {
                issues
                    .iter()
                    .filter_map(|issue| issue["path"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set_cookie_cookie(&self) -> Option<String> {
        self.headers
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find_map(|cookie| {
                let pair = cookie.split(';').next()?.trim();
                let (name, value) = pair.split_once('=')?;
                if name == "ironpipe_session" && !value.is_empty() {
                    Some(value.to_owned())
                } else {
                    None
                }
            })
    }
}

/// Creates a manual run for a published workflow, for running-state tests.
pub async fn active_run_for(app: &TestApp, workflow_id: WorkflowId) -> ironpipe_core::RunId {
    let workflow = app.store.get_workflow(workflow_id).await.unwrap().unwrap();
    let version_id = workflow.published_version_id.unwrap();
    let version = app.store.get_version(version_id).await.unwrap().unwrap();
    let run_id = RunId::new();
    app.store
        .create_run(ironpipe_core::store::NewRun {
            id: run_id,
            workflow_id,
            version_id: Some(version_id),
            definition: version.definition,
            trigger_node: "schedule".to_owned(),
            mode: ironpipe_core::RunMode::Published,
            input: Vec::new(),
            target_node: None,
            reuse: std::collections::BTreeMap::new(),
            parent: None,
            dedupe_key: None,
            created_at: app.fake.now(),
        })
        .await
        .unwrap();
    run_id
}

/// Marks a run cancelled so it is no longer active.
pub async fn cancel_run(app: &TestApp, run_id: RunId) {
    app.store
        .set_run_status(run_id, RunStatus::Cancelled, None, app.fake.now())
        .await
        .unwrap();
}
