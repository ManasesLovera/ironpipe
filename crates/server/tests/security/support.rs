//! Shared helpers for the security tests: an in-memory or SQLite app with a
//! fake clock, request builders, workflow/credential helpers, and a small local
//! HTTP server for outbound request tests.

#![allow(dead_code)]

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{State, connect_info::MockConnectInfo},
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode,
        header::{CONTENT_TYPE, ORIGIN, SET_COOKIE},
    },
    routing::get,
};
use http_body_util::BodyExt;
use ironpipe_core::{
    Clock, RunId, Workflow,
    store::Store,
    testkit::{FakeClock, MemoryStore},
};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

/// A valid 32-byte encryption key for in-memory tests.
pub const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

/// The default test password.
pub const PASSWORD: &str = "correct horse battery";

pub struct TestApp {
    _dir: TempDir,
    pub dir: PathBuf,
    pub state: AppState,
    pub clock: Arc<FakeClock>,
    pub config: Config,
    pub memory: Option<Arc<MemoryStore>>,
    router: OnceLock<Router>,
}

impl TestApp {
    /// An in-memory app with default configuration.
    pub async fn memory() -> Self {
        Self::build(ConfigOverrides::default(), false).await
    }

    /// An in-memory app with configuration overrides.
    pub async fn memory_with(overrides: ConfigOverrides) -> Self {
        Self::build(overrides, false).await
    }

    /// A SQLite-backed app whose data directory holds the database and key file.
    pub async fn sqlite() -> Self {
        Self::build(ConfigOverrides::default(), true).await
    }

    async fn build(mut overrides: ConfigOverrides, sqlite: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        if overrides.data_dir.is_none() {
            overrides.data_dir = Some(path.clone());
        }
        let missing = path.join("ironpipe.toml");
        let config = Config::load_sources(overrides, &|_| None, &missing, false).unwrap();
        let clock = Arc::new(FakeClock::default());
        let (store, memory, env_key) = if sqlite {
            (None, None, None)
        } else {
            let memory = Arc::new(MemoryStore::new());
            let store: Arc<dyn Store> = memory.clone();
            (Some(store), Some(memory), Some(TEST_KEY.to_owned()))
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
        let router = OnceLock::new();
        router.get_or_init(|| app(state.clone()));
        Self {
            _dir: dir,
            dir: path,
            state,
            clock,
            config,
            memory,
            router,
        }
    }

    pub fn app(&self) -> Router {
        self.router.get_or_init(|| app(self.state.clone())).clone()
    }

    pub fn origin(&self) -> String {
        self.config
            .public_url
            .as_str()
            .trim_end_matches('/')
            .to_owned()
    }

    pub fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.clock.now()
    }

    pub fn advance(&self, by: Duration) {
        self.clock.advance(by);
    }

    pub fn call(&self, method: Method, path: &str) -> Call<'_> {
        Call {
            app: self,
            method,
            path: path.to_owned(),
            body: None,
            stream_body: None,
            content_type: None,
            headers: Vec::new(),
            connect_info: None,
        }
    }

    pub async fn get(&self, path: &str) -> TestResponse {
        self.call(Method::GET, path).send().await
    }

    /// Signs the owner up and returns the session cookie.
    pub async fn setup(&self) -> String {
        let response = self
            .call(Method::POST, "/api/setup")
            .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC" }))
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

    /// Logs in and returns the session cookie.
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
        assert_eq!(response.status, StatusCode::CREATED, "{}", response.text);
        response.json["id"].as_str().unwrap().to_owned()
    }

    pub async fn publish(&self, cookie: &str, id: &str) -> TestResponse {
        self.call(Method::POST, &format!("/api/workflows/{id}/publish"))
            .session(cookie)
            .json(json!({ "name": "v1", "description": "Test version" }))
            .send()
            .await
    }

    pub async fn create_workflow_and_publish(&self, cookie: &str, draft: Value) -> String {
        let id = self.create_workflow(cookie, draft).await;
        let response = self.publish(cookie, &id).await;
        assert_eq!(response.status, StatusCode::OK, "{}", response.text);
        id
    }

    pub async fn create_credential(
        &self,
        cookie: &str,
        name: &str,
        kind: &str,
        data: Value,
    ) -> String {
        let response = self
            .call(Method::POST, "/api/credentials")
            .session(cookie)
            .json(json!({ "name": name, "type": kind, "data": data }))
            .send()
            .await;
        assert_eq!(response.status, StatusCode::CREATED, "{}", response.text);
        response.json["id"].as_str().unwrap().to_owned()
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
        assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text);
        response.json["run_id"].as_str().unwrap().parse().unwrap()
    }

    pub async fn run_detail(&self, cookie: &str, run_id: RunId) -> Value {
        let response = self
            .call(Method::GET, &format!("/api/runs/{run_id}"))
            .cookie(cookie)
            .send()
            .await;
        assert_eq!(response.status, StatusCode::OK, "{}", response.text);
        response.json
    }

    pub async fn wait_status(&self, cookie: &str, run_id: RunId, want: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let detail = self.run_detail(cookie, run_id).await;
                let status = detail["status"].as_str().unwrap_or_default();
                if status == want {
                    return detail;
                }
                assert!(
                    !matches!(status, "success" | "failed" | "cancelled"),
                    "run {run_id} ended as {status} instead of {want}: {detail}"
                );
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("the run reaches the expected status")
    }

    pub async fn wait_terminal(&self, cookie: &str, run_id: RunId) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let detail = self.run_detail(cookie, run_id).await;
                if matches!(
                    detail["status"].as_str(),
                    Some("success" | "failed" | "cancelled")
                ) {
                    return detail;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("the run ends")
    }
}

pub struct Call<'a> {
    app: &'a TestApp,
    method: Method,
    path: String,
    body: Option<Vec<u8>>,
    stream_body: Option<Body>,
    content_type: Option<String>,
    headers: Vec<(HeaderName, HeaderValue)>,
    connect_info: Option<SocketAddr>,
}

impl Call<'_> {
    pub fn json(mut self, body: Value) -> Self {
        self.body = Some(serde_json::to_vec(&body).unwrap());
        self.content_type = Some("application/json".to_owned());
        self
    }

    pub fn raw_body(mut self, body: impl Into<Vec<u8>>, content_type: &str) -> Self {
        self.body = Some(body.into());
        self.content_type = Some(content_type.to_owned());
        self
    }

    pub fn form(mut self, pairs: &[(&str, &str)]) -> Self {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for (key, value) in pairs {
            serializer.append_pair(key, value);
        }
        self.body = Some(serializer.finish().into_bytes());
        self.content_type = Some("application/x-www-form-urlencoded".to_owned());
        self
    }

    /// A request body that never finishes, for timeout tests.
    pub fn pending_stream_body(mut self, content_type: &str) -> Self {
        self.stream_body = Some(Body::from_stream(futures_util::stream::pending::<
            Result<Bytes, std::convert::Infallible>,
        >()));
        self.content_type = Some(content_type.to_owned());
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

    pub fn bearer(self, token: &str) -> Self {
        self.header(
            HeaderName::from_static("authorization"),
            &format!("Bearer {token}"),
        )
    }

    pub fn header(mut self, name: HeaderName, value: &str) -> Self {
        self.headers
            .push((name, HeaderValue::from_str(value).unwrap()));
        self
    }

    pub fn with_addr(mut self, addr: SocketAddr) -> Self {
        self.connect_info = Some(addr);
        self
    }

    pub async fn send(mut self) -> TestResponse {
        let mut builder = Request::builder().method(self.method).uri(&self.path);
        if let Some(content_type) = &self.content_type {
            builder = builder.header(CONTENT_TYPE, content_type);
        }
        for (name, value) in &self.headers {
            builder = builder.header(name.clone(), value.clone());
        }
        if let Some(addr) = self.connect_info {
            builder = builder.extension(MockConnectInfo(addr));
        }
        let body = match (self.stream_body.take(), self.body.take()) {
            (Some(stream), _) => stream,
            (None, Some(bytes)) => Body::from(bytes),
            (None, None) => Body::empty(),
        };
        let request = builder.body(body).unwrap();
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

    pub fn error_code(&self) -> &str {
        self.json["error"]["code"].as_str().unwrap_or("")
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn raw_set_cookies(&self) -> Vec<String> {
        self.headers
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .map(str::to_owned)
            .collect()
    }

    /// The `name=value` part of the session cookie set by the response.
    pub fn set_cookie_cookie(&self) -> Option<String> {
        self.raw_set_cookies().into_iter().find_map(|cookie| {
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

pub fn node(id: &str, node_type: &str, params: Value) -> Value {
    json!({
        "id": id,
        "type": node_type,
        "type_version": 1,
        "name": id,
        "position": { "x": 0.0, "y": 0.0 },
        "params": params,
    })
}

pub fn edge(from: &str, to: &str) -> Value {
    edge_port(from, "main", to, "main")
}

pub fn edge_port(from: &str, output: &str, to: &str, input: &str) -> Value {
    json!({ "from": from, "output": output, "to": to, "input": input })
}

pub fn workflow(name: &str, nodes: Vec<Value>, edges: Vec<Value>) -> Value {
    json!({
        "format": 1,
        "name": name,
        "settings": {
            "timezone": "UTC",
            "timeout_ms": 300_000,
            "error_workflow": null,
            "save_runs": "all",
        },
        "nodes": nodes,
        "edges": edges,
    })
}

pub fn set_params(field: &str, value: Value) -> Value {
    let kind = if value.is_string() { "string" } else { "json" };
    json!({
        "mode": "add_replace",
        "fields": [{ "path": field, "type": kind, "value": value }],
    })
}

pub fn webhook_params(path: &str, extra: Value) -> Value {
    let mut params = json!({
        "path": path,
        "method": "POST",
        "authentication": "none",
        "response_mode": "immediate",
    });
    if let (Some(base), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    params
}

pub fn http_params(url: &str, extra: Value) -> Value {
    let mut params = json!({
        "method": "GET",
        "url": url,
        "query": [],
        "headers": [],
        "auth_type": "none",
        "body_type": "none",
        "response_type": "auto",
        "include_status": false,
        "include_headers": false,
        "mode": "all",
        "concurrency": 4,
        "timeout_ms": 5_000,
        "redirect": "follow",
        "max_redirects": 5,
        "max_response_bytes": 1_048_576,
    });
    if let (Some(base), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    params
}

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

pub fn resume_path(app: &TestApp, link: &str) -> String {
    let origin = app.origin();
    link.strip_prefix(&origin)
        .unwrap_or_else(|| panic!("resume link {link} does not start with {origin}"))
        .to_owned()
}

/// A local HTTP server bound to loopback for outbound request tests.
pub struct LocalServer {
    pub url: String,
    pub hits: Arc<AtomicUsize>,
    handle: tokio::task::JoinHandle<()>,
}

impl LocalServer {
    pub async fn start(router: Router, hits: Arc<AtomicUsize>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Self {
            url: format!("http://{addr}"),
            hits,
            handle,
        }
    }

    /// A server that answers every request with `{"ok":true}` and counts hits.
    pub async fn counted() -> Self {
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        let router = Router::new().fallback(move || {
            let counter = Arc::clone(&counter);
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                (StatusCode::OK, Json(json!({ "ok": true })))
            }
        });
        Self::start(router, hits).await
    }

    /// A server whose `/echo` endpoint returns the received `Authorization` header.
    pub async fn echo_auth() -> Self {
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        let router = Router::new().route(
            "/echo",
            get(move |headers: HeaderMap| {
                let counter = Arc::clone(&counter);
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    let authorization = headers
                        .get("authorization")
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or("")
                        .to_owned();
                    (StatusCode::OK, Json(json!({ "echo": authorization })))
                }
            }),
        );
        Self::start(router, hits).await
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

type CapturedAuth = Arc<Mutex<Vec<Option<String>>>>;

/// A server that records every received `Authorization` header at `/landing`.
pub async fn capturing_server() -> (LocalServer, CapturedAuth) {
    let captured: CapturedAuth = Arc::new(Mutex::new(Vec::new()));
    let hits = Arc::new(AtomicUsize::new(0));
    let state_captured = Arc::clone(&captured);
    let state_hits = Arc::clone(&hits);
    let router = Router::new()
        .route(
            "/landing",
            get(
                |State((captured, hits)): State<(CapturedAuth, Arc<AtomicUsize>)>,
                 headers: HeaderMap| async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let authorization = headers
                        .get("authorization")
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_owned);
                    captured
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(authorization);
                    (StatusCode::OK, Json(json!({ "ok": true })))
                },
            ),
        )
        .with_state((state_captured, state_hits));
    let server = LocalServer::start(router, Arc::clone(&hits)).await;
    (server, captured)
}

/// Converts a draft to the `Workflow` type the engine uses, for helpers that
/// build it from JSON.
pub fn parsed_workflow(draft: &Value) -> Workflow {
    Workflow::from_value(draft.clone()).expect("the test workflow is valid")
}
