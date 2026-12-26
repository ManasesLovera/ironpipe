//! Shared helpers for the resume and timer integration tests: an in-memory or
//! SQLite app with a fake clock, an optional running server with background
//! services, and request builders.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode,
        header::{CONTENT_TYPE, ORIGIN, SET_COOKIE},
    },
};
use chrono::{DateTime, Utc};
use http_body_util::BodyExt;
use ironpipe_core::{
    Clock, NodeSpec, RunId, RunStatus, StepStatus, SuspensionId, Workflow,
    store::{Store, TokenHash},
    testkit::{FakeClock, MemoryStore, WorkflowBuilder},
};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use ironpipe_store::SqliteStore;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

/// A valid 32-byte encryption key for tests.
pub const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

/// A fake clock that remembers the deadline of its latest sleep.
#[derive(Debug)]
pub struct RecordingClock {
    inner: Arc<FakeClock>,
    last_deadline: Mutex<Option<DateTime<Utc>>>,
}

impl RecordingClock {
    pub fn new(inner: Arc<FakeClock>) -> Self {
        Self {
            inner,
            last_deadline: Mutex::new(None),
        }
    }

    pub fn last_deadline(&self) -> Option<DateTime<Utc>> {
        *self
            .last_deadline
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl Clock for RecordingClock {
    fn now(&self) -> DateTime<Utc> {
        self.inner.now()
    }

    async fn sleep_until(&self, deadline: DateTime<Utc>) {
        *self
            .last_deadline
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(deadline);
        self.inner.sleep_until(deadline).await;
    }
}

enum Backend {
    Memory(Arc<MemoryStore>),
    Sqlite,
}

pub struct TestApp {
    _dir: TempDir,
    pub dir: std::path::PathBuf,
    pub state: AppState,
    pub store: Arc<dyn Store>,
    pub fake: Arc<FakeClock>,
    pub clock: Arc<RecordingClock>,
    pub config: Config,
    backend: Backend,
    shutdown: Option<CancellationToken>,
    server: Option<JoinHandle<std::io::Result<()>>>,
}

impl TestApp {
    /// An in-memory app with the server's background services running.
    pub async fn new() -> Self {
        Self::build(Backend::Memory(Arc::new(MemoryStore::new())), true, None).await
    }

    /// An in-memory app with background services and a custom public URL.
    pub async fn with_public_url(public_url: &str) -> Self {
        Self::build(
            Backend::Memory(Arc::new(MemoryStore::new())),
            true,
            Some(public_url),
        )
        .await
    }

    /// An in-memory app without background services and with a custom public URL.
    pub async fn routes_only_with_public_url(public_url: &str) -> Self {
        Self::build(
            Backend::Memory(Arc::new(MemoryStore::new())),
            false,
            Some(public_url),
        )
        .await
    }

    /// An in-memory app without background services, for testing pages alone.
    pub async fn routes_only() -> Self {
        Self::build(Backend::Memory(Arc::new(MemoryStore::new())), false, None).await
    }

    /// An app backed by a SQLite file, so state survives reopening it.
    pub async fn sqlite() -> Self {
        Self::build(Backend::Sqlite, true, None).await
    }

    async fn build(backend: Backend, start_services: bool, public_url: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let overrides = ConfigOverrides {
            data_dir: Some(path.clone()),
            public_url: public_url.map(str::to_owned),
            ..ConfigOverrides::default()
        };
        let missing = path.join("ironpipe.toml");
        let config = Config::load_sources(overrides, &|_| None, &missing, false).unwrap();
        let fake = Arc::new(FakeClock::default());
        let clock = Arc::new(RecordingClock::new(Arc::clone(&fake)));
        let store = open_store(&backend, &config).await;
        let state = open_state(&config, &clock, Arc::clone(&store)).await;
        let mut app = Self {
            _dir: dir,
            dir: path,
            state,
            store,
            fake,
            clock,
            config,
            backend,
            shutdown: None,
            server: None,
        };
        if start_services {
            app.start_services().await;
        }
        app
    }

    pub async fn start_services(&mut self) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let shutdown = CancellationToken::new();
        let state = self.state.clone();
        let shutdown_clone = shutdown.clone();
        let handle = tokio::spawn(ironpipe_server::run(state, listener, shutdown_clone));
        self.shutdown = Some(shutdown);
        self.server = Some(handle);
    }

    pub async fn stop_services(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            shutdown.cancel();
        }
        if let Some(handle) = self.server.take() {
            tokio::time::timeout(Duration::from_secs(5), handle)
                .await
                .expect("the server stops")
                .expect("the server task")
                .expect("the server result");
        }
    }

    /// Stops the server, reopens the state from the same store, and starts it again.
    pub async fn restart(&mut self) {
        self.stop_services().await;
        let store = open_store(&self.backend, &self.config).await;
        self.store = store.clone();
        self.state = open_state(&self.config, &self.clock, store).await;
        self.start_services().await;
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

    pub fn now(&self) -> DateTime<Utc> {
        self.fake.now()
    }

    pub fn advance(&self, by: Duration) {
        self.fake.advance(by);
    }

    pub fn advance_to(&self, target: DateTime<Utc>) {
        let now = self.fake.now();
        if target >= now {
            self.fake
                .advance((target - now).to_std().expect("non-negative time"));
        } else {
            self.fake.set(target);
        }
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

    /// Starts a manual run of a draft and returns its run ID.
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

    /// Reads a run through the authenticated API.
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

    /// Reads a run through the authenticated API and returns the resume link its
    /// step log shows to the owner.
    pub async fn resume_link(&self, cookie: &str, run_id: RunId) -> String {
        let detail = self.run_detail(cookie, run_id).await;
        extract_resume_link(&detail)
            .unwrap_or_else(|| panic!("no resume link in run detail: {detail}"))
    }

    pub async fn load_run(&self, run_id: RunId) -> ironpipe_core::store::RunState {
        self.store.load_run(run_id).await.unwrap().unwrap()
    }

    pub async fn wait_status(
        &self,
        run_id: RunId,
        expected: RunStatus,
    ) -> ironpipe_core::store::RunState {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let state = self.load_run(run_id).await;
                if state.run.status == expected {
                    return state;
                }
                if state.run.status.is_terminal() {
                    panic!(
                        "run {run_id} ended as {:?} instead of {expected:?}: {:?}",
                        state.run.status, state.run.error
                    );
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the run reaches the expected status")
    }

    pub async fn wait_terminal(&self, run_id: RunId) -> ironpipe_core::store::RunState {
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
        .unwrap_or_else(|_| panic!("run {run_id} did not end"))
    }

    pub async fn wait_waiting(&self, run_id: RunId) -> ironpipe_core::store::RunState {
        self.wait_status(run_id, RunStatus::Waiting).await
    }

    /// Waits until the timer service sleeps on `deadline`.
    pub async fn wait_sleeping_until(&self, deadline: DateTime<Utc>) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if self.clock.last_deadline() == Some(deadline) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the timer service sleeps on the expected deadline");
    }

    /// Inserts a suspension into the store without running a step, for bulk timer
    /// measurements. The run must still be active.
    pub fn suspension_id() -> SuspensionId {
        SuspensionId::new()
    }

    pub async fn add_future_suspension(&self, run_id: RunId, index: u32, wake_at: DateTime<Utc>) {
        let now = self.now();
        let node_id = format!("fake_{index}");
        let token_hash = TokenHash(format!("fake-token-{index}").into_bytes());
        let step = ironpipe_core::store::StepRecord {
            node_id: node_id.clone(),
            seq: 1_000_000 + u64::from(index),
            status: StepStatus::Waiting,
            attempts: 1,
            input: Default::default(),
            output: None,
            error: None,
            logs: Vec::new(),
            started_at: Some(now),
            ended_at: None,
        };
        self.store
            .create_suspension(
                ironpipe_core::store::Suspension {
                    id: Self::suspension_id(),
                    run_id,
                    node_id,
                    kind: ironpipe_core::SuspendKind::Timer,
                    token_hash: Some(token_hash),
                    wake_at: Some(wake_at),
                    page: json!({ "kind": "timer" }),
                    child_run_ids: Vec::new(),
                    created_at: now,
                    claimed_at: None,
                    resume_data: None,
                    cancelled_at: None,
                },
                step,
            )
            .await
            .unwrap();
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            shutdown.cancel();
        }
    }
}

async fn open_store(backend: &Backend, config: &Config) -> Arc<dyn Store> {
    match backend {
        Backend::Memory(memory) => Arc::clone(memory) as Arc<dyn Store>,
        Backend::Sqlite => {
            Arc::new(SqliteStore::open(config.db_path()).await.unwrap()) as Arc<dyn Store>
        }
    }
}

async fn open_state(
    config: &Config,
    clock: &Arc<RecordingClock>,
    store: Arc<dyn Store>,
) -> AppState {
    AppState::open_with(
        config.clone(),
        OpenOptions {
            clock: Some(Arc::clone(clock) as Arc<dyn Clock>),
            env_key: Some(TEST_KEY.to_owned()),
            store: Some(store),
        },
    )
    .await
    .unwrap()
}

/// Extracts the first resume link from the logs of a run detail response.
pub fn extract_resume_link(detail: &Value) -> Option<String> {
    let steps = detail.get("steps")?.as_array()?;
    for step in steps {
        let logs = step.get("logs")?.as_array()?;
        for entry in logs {
            let message = entry.get("message")?.as_str()?;
            if let Some(link) = message.strip_prefix("Resume link: ") {
                let link = link.trim();
                if !link.is_empty() {
                    return Some(link.to_owned());
                }
            }
        }
    }
    None
}

/// The path of a resume link for requests against the test app.
pub fn resume_path(app: &TestApp, link: &str) -> String {
    let origin = app.origin();
    link.strip_prefix(&origin)
        .unwrap_or_else(|| panic!("resume link {link} does not start with {origin}"))
        .to_owned()
}

/// A manual workflow with one approval step and approved/rejected/timeout branches.
pub fn approval_workflow(message: &str, details: &str, extra: Value) -> Workflow {
    let mut params = json!({
        "message": message,
        "details": details,
        "allow_comment": true,
        "approve_label": "Approve",
        "reject_label": "Reject",
    });
    if let (Some(base), Some(extra_map)) = (params.as_object_mut(), extra.as_object()) {
        for (key, value) in extra_map {
            base.insert(key.clone(), value.clone());
        }
    }
    WorkflowBuilder::new("Approval workflow")
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(NodeSpec::new("approve", "logic.approval").with_params(params))
        .spec(
            NodeSpec::new("approved_step", "logic.set").with_params(json!({
                "mode": "add_replace",
                "fields": [{ "path": "branch", "type": "string", "value": "approved" }]
            })),
        )
        .spec(
            NodeSpec::new("rejected_step", "logic.set").with_params(json!({
                "mode": "add_replace",
                "fields": [{ "path": "branch", "type": "string", "value": "rejected" }]
            })),
        )
        .spec(
            NodeSpec::new("timeout_step", "logic.set").with_params(json!({
                "mode": "add_replace",
                "fields": [{ "path": "branch", "type": "string", "value": "timeout" }]
            })),
        )
        .edge("start", "approve")
        .connect("approve", "approved", "approved_step", "main")
        .connect("approve", "rejected", "rejected_step", "main")
        .connect("approve", "timeout", "timeout_step", "main")
        .build()
}

/// A manual workflow with one wait step and main/timeout branches.
pub fn wait_workflow(params: Value) -> Workflow {
    WorkflowBuilder::new("Wait workflow")
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(NodeSpec::new("wait", "logic.wait").with_params(params))
        .spec(NodeSpec::new("main_step", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [{ "path": "branch", "type": "string", "value": "main" }]
        })))
        .spec(
            NodeSpec::new("timeout_step", "logic.set").with_params(json!({
                "mode": "add_replace",
                "fields": [{ "path": "branch", "type": "string", "value": "timeout" }]
            })),
        )
        .edge("start", "wait")
        .connect("wait", "main", "main_step", "main")
        .connect("wait", "timeout", "timeout_step", "main")
        .build()
}

pub fn form_fields() -> Value {
    json!([
        {
            "key": "note",
            "label": "Note",
            "type": "text",
            "required": true,
            "placeholder": "Write a note",
            "options": []
        },
        {
            "key": "agree",
            "label": "I agree",
            "type": "checkbox",
            "required": false,
            "placeholder": "",
            "options": []
        }
    ])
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

    pub fn form(mut self, pairs: &[(&str, &str)]) -> Self {
        self.body = Some(
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs.iter().copied())
                .finish()
                .into_bytes(),
        );
        self.content_type = Some("application/x-www-form-urlencoded");
        self
    }

    pub fn raw_body(mut self, body: impl Into<Vec<u8>>, content_type: &'static str) -> Self {
        self.body = Some(body.into());
        self.content_type = Some(content_type);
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

    pub fn header(&self, name: HeaderName) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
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
