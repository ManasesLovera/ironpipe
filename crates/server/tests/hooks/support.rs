//! Support for the hooks tests: an app over an in-memory store, request
//! builders, and small workflow helpers.

#![allow(dead_code)]

use std::{net::SocketAddr, sync::Arc};

use axum::{
    Router,
    body::Body,
    extract::connect_info::MockConnectInfo,
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode,
        header::{CONTENT_TYPE, ORIGIN, SET_COOKIE},
    },
};
use http_body_util::BodyExt;
use ironpipe_core::{
    Clock, RunId,
    store::{RunState, RunStore, Store},
    testkit::{FakeClock, MemoryStore},
};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{net::TcpListener, sync::oneshot};
use tower::ServiceExt;

pub const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

pub struct TestApp {
    _dir: TempDir,
    pub state: AppState,
    pub store: Arc<MemoryStore>,
    pub clock: Arc<FakeClock>,
    pub config: Config,
}

impl TestApp {
    pub async fn new() -> Self {
        Self::with_overrides(ConfigOverrides::default()).await
    }

    pub async fn with_overrides(mut overrides: ConfigOverrides) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        if overrides.data_dir.is_none() {
            overrides.data_dir = Some(path.clone());
        }
        let missing = path.join("ironpipe.toml");
        let config = Config::load_sources(overrides, &|_| None, &missing, false).unwrap();
        let clock = Arc::new(FakeClock::default());
        let store = Arc::new(MemoryStore::new());
        let state = AppState::open_with(
            config.clone(),
            OpenOptions {
                clock: Some(clock.clone()),
                env_key: Some(TEST_KEY.to_owned()),
                store: Some(Arc::clone(&store) as Arc<dyn Store>),
            },
        )
        .await
        .unwrap();
        Self {
            _dir: dir,
            state,
            store,
            clock,
            config,
        }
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

    pub fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.clock.now()
    }

    pub fn call(&self, method: Method, path: &str) -> Call<'_> {
        Call {
            app: self,
            method,
            path: path.to_owned(),
            body: None,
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

    pub async fn load_run(&self, run_id: RunId) -> RunState {
        self.store.load_run(run_id).await.unwrap().unwrap()
    }

    pub async fn wait_terminal(&self, run_id: RunId) -> RunState {
        for _ in 0..10_000 {
            let state = self.load_run(run_id).await;
            if state.run.status.is_terminal() {
                return state;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        panic!("the run did not end");
    }
}

pub struct Call<'a> {
    app: &'a TestApp,
    method: Method,
    path: String,
    body: Option<Vec<u8>>,
    content_type: Option<&'static str>,
    headers: Vec<(HeaderName, HeaderValue)>,
    connect_info: Option<SocketAddr>,
}

impl Call<'_> {
    pub fn json(mut self, body: Value) -> Self {
        self.body = Some(serde_json::to_vec(&body).unwrap());
        self.content_type = Some("application/json");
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

    pub async fn send(self) -> TestResponse {
        let mut builder = Request::builder().method(self.method).uri(&self.path);
        if let Some(content_type) = self.content_type {
            builder = builder.header(CONTENT_TYPE, content_type);
        }
        for (name, value) in &self.headers {
            builder = builder.header(name.clone(), value.clone());
        }
        if let Some(addr) = self.connect_info {
            builder = builder.extension(MockConnectInfo(addr));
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
    json!({ "from": from, "output": "main", "to": to, "input": "main" })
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

/// Webhook params with defaults, overridden by `extra`.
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

pub fn set_greeting_params(value: &str) -> Value {
    json!({
        "mode": "add_replace",
        "fields": [{ "path": "greeting", "type": "string", "value": value }],
    })
}

pub async fn create_workflow(app: &TestApp, cookie: &str, draft: Value) -> String {
    let response = app
        .call(Method::POST, "/api/workflows")
        .session(cookie)
        .json(json!({ "draft": draft }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text);
    response.json["id"].as_str().unwrap().to_owned()
}

pub async fn publish(app: &TestApp, cookie: &str, id: &str) -> TestResponse {
    app.call(Method::POST, &format!("/api/workflows/{id}/publish"))
        .session(cookie)
        .json(json!({ "name": "v1", "description": "Test version" }))
        .send()
        .await
}

pub async fn create_workflow_and_publish(app: &TestApp, cookie: &str, draft: Value) -> String {
    let id = create_workflow(app, cookie, draft).await;
    let response = publish(app, cookie, &id).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    id
}

pub async fn create_credential(
    app: &TestApp,
    cookie: &str,
    name: &str,
    kind: &str,
    data: Value,
) -> String {
    let response = app
        .call(Method::POST, "/api/credentials")
        .session(cookie)
        .json(json!({ "name": name, "type": kind, "data": data }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text);
    response.json["id"].as_str().unwrap().to_owned()
}

/// A simple published webhook workflow with one Set step.
pub fn webhook_set_workflow(name: &str, path: &str, extra: Value) -> Value {
    workflow(
        name,
        vec![
            node("hook", "trigger.webhook", webhook_params(path, extra)),
            node("set", "logic.set", set_greeting_params("hi")),
        ],
        vec![edge("hook", "set")],
    )
}

pub fn path_of(id: &str) -> String {
    format!("/api/workflows/{id}/listen")
}

/// A local HTTP endpoint that holds one request until released, for wait-limit
/// tests.
pub struct HeldServer {
    pub url: String,
    started: Option<oneshot::Receiver<()>>,
    release: Option<oneshot::Sender<()>>,
}

impl HeldServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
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

impl Drop for HeldServer {
    fn drop(&mut self) {
        self.release();
    }
}
