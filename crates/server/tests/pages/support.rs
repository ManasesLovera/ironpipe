//! Shared helpers for the public page tests.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode,
        header::{CONTENT_TYPE, ORIGIN, SET_COOKIE},
    },
    response::Response,
};
use http_body_util::BodyExt;
use ironpipe_core::{
    Clock, RunId, VersionId, Workflow, WorkflowId,
    store::{Publish, SettingsStore, Store, TriggerKind, TriggerSpec, WorkflowStore},
    testkit::{FakeClock, MemoryStore},
};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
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
        let config = config_from(&path, overrides);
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

    /// Signs the owner up and returns the session cookie value.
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

    /// Seeds and publishes a workflow with the given active triggers.
    pub async fn publish(&self, draft: Workflow, triggers: Vec<TriggerSpec>) -> WorkflowId {
        let id = WorkflowId::new();
        self.store
            .create_workflow(id, draft, self.clock.now())
            .await
            .unwrap();
        self.store
            .publish(Publish {
                workflow_id: id,
                expected_revision: 1,
                version_id: VersionId::new(),
                name: "v1".to_owned(),
                description: String::new(),
                triggers,
                now: self.clock.now(),
            })
            .await
            .unwrap();
        id
    }

    pub async fn publish_one(
        &self,
        draft: Workflow,
        node_id: &str,
        kind: TriggerKind,
        path: &str,
    ) -> WorkflowId {
        self.publish(
            draft,
            vec![TriggerSpec {
                node_id: node_id.to_owned(),
                kind,
                method: None,
                path: Some(path.to_owned()),
            }],
        )
        .await
    }

    pub async fn set_setting(&self, key: &str, value: Value) {
        self.store
            .set_settings(BTreeMap::from([(key.to_owned(), value)]))
            .await
            .unwrap();
    }
}

pub fn config_from(dir: &Path, mut overrides: ConfigOverrides) -> Config {
    if overrides.data_dir.is_none() {
        overrides.data_dir = Some(dir.to_path_buf());
    }
    let missing = dir.join("ironpipe.toml");
    Config::load_sources(overrides, &|_| None, &missing, false).unwrap()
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

    pub fn body_bytes(mut self, body: Vec<u8>, content_type: &'static str) -> Self {
        self.body = Some(body);
        self.content_type = Some(content_type);
        self
    }

    pub fn cookie(self, cookie: &str) -> Self {
        self.cookie_pair(&format!("ironpipe_session={cookie}"))
    }

    pub fn cookie_pair(self, pair: &str) -> Self {
        self.header(HeaderName::from_static("cookie"), pair)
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

    pub fn header(&self, name: HeaderName) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    }

    pub fn raw_set_cookies(&self) -> Vec<String> {
        self.headers
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .map(str::to_owned)
            .collect()
    }

    pub fn set_cookie_cookie(&self) -> Option<String> {
        self.cookie_pair("ironpipe_session=").map(|pair| {
            pair.split_once('=')
                .map(|(_, v)| v.to_owned())
                .unwrap_or_default()
        })
    }

    /// Returns the `name=value` pair of the first cookie whose name starts with `prefix`.
    pub fn cookie_pair(&self, prefix: &str) -> Option<String> {
        self.raw_set_cookies().into_iter().find_map(|cookie| {
            let pair = cookie.split(';').next()?.trim();
            if pair.starts_with(prefix) {
                Some(pair.to_owned())
            } else {
                None
            }
        })
    }

    pub fn location(&self) -> Option<String> {
        self.header(axum::http::header::LOCATION)
    }
}

/// A local HTTP endpoint that holds one request until released.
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
            let body = "{\"text\":\"released reply\"}";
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

/// Parses `event: ...` / `data: ...` frames from an SSE body.
pub fn sse_events(body: &str) -> Vec<(String, Value)> {
    let mut events = Vec::new();
    for block in body.split("\n\n") {
        let mut name = String::new();
        let mut data = String::new();
        for line in block.lines() {
            if let Some(rest) = line.strip_prefix("event:") {
                name = rest.trim().to_owned();
            } else if let Some(rest) = line.strip_prefix("data:") {
                data = rest.trim().to_owned();
            }
        }
        if !name.is_empty() {
            let value: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
            events.push((name, value));
        }
    }
    events
}

pub async fn run_ids(app: &TestApp, workflow_id: WorkflowId) -> Vec<RunId> {
    use ironpipe_core::store::{RunFilter, RunStore};
    app.store
        .list_runs(&RunFilter {
            workflow_id: Some(workflow_id),
            limit: 100,
            ..RunFilter::default()
        })
        .await
        .unwrap()
        .runs
        .into_iter()
        .map(|run| run.id)
        .collect()
}
