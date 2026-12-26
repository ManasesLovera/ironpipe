use std::path::{Path, PathBuf};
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
    Clock, RunId, Workflow, WorkflowId,
    store::{RunState, RunStore, Store, WorkflowStore},
    testkit::{FakeClock, MemoryStore},
};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use serde_json::Value;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tower::ServiceExt;

pub const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

pub struct TestApp {
    _dir: TempDir,
    pub dir: PathBuf,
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
            dir: path,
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

    /// Signs the owner up and returns the session cookie.
    pub async fn setup(&self) -> String {
        let response = self
            .call(Method::POST, "/api/setup")
            .json(serde_json::json!({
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

    pub async fn seed_workflow(&self, draft: Workflow) -> WorkflowId {
        let id = WorkflowId::new();
        self.store
            .create_workflow(id, draft, self.clock.now())
            .await
            .unwrap();
        id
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

/// Opens a server-sent event stream for a run.
pub async fn open_events(
    app: &TestApp,
    cookie: &str,
    run_id: RunId,
    last_event_id: Option<u64>,
) -> Response {
    let mut builder = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/runs/{run_id}/events"))
        .header("cookie", format!("ironpipe_session={cookie}"));
    if let Some(id) = last_event_id {
        builder = builder.header("last-event-id", id.to_string());
    }
    let request = builder.body(Body::empty()).unwrap();
    app.app().oneshot(request).await.unwrap()
}

#[derive(Debug)]
pub struct SseEvent {
    pub id: Option<u64>,
    pub event: String,
    pub data: Value,
}

impl SseEvent {
    /// Checks that the event name is the serialized `type` and the data carries the ID.
    pub fn check_shape(&self) -> &Value {
        assert_eq!(
            self.data["type"].as_str(),
            Some(self.event.as_str()),
            "event name must equal the serialized type: {}",
            self.data
        );
        assert_eq!(
            self.data["id"].as_u64(),
            self.id,
            "data id must equal the SSE id: {}",
            self.data
        );
        &self.data
    }
}

#[derive(Debug)]
pub enum SseFrame {
    Comment,
    Event(SseEvent),
}

pub struct SseConnection {
    body: Body,
    buffer: String,
    eof: bool,
}

impl SseConnection {
    pub fn new(response: Response) -> Self {
        assert_eq!(response.status(), StatusCode::OK);
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        assert!(
            content_type.starts_with("text/event-stream"),
            "unexpected content type: {content_type}"
        );
        Self {
            body: response.into_body(),
            buffer: String::new(),
            eof: false,
        }
    }

    pub async fn next_frame(&mut self) -> Option<SseFrame> {
        loop {
            if let Some(index) = self.buffer.find("\n\n") {
                let block = self.buffer[..index].to_owned();
                self.buffer.drain(..index + 2);
                return Some(parse_frame(&block));
            }
            if self.eof {
                return None;
            }
            match self.body.frame().await {
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        self.buffer.push_str(&String::from_utf8_lossy(&data[..]));
                    }
                }
                Some(Err(error)) => panic!("SSE body failed: {error}"),
                None => {
                    self.eof = true;
                    if self.buffer.trim().is_empty() {
                        return None;
                    }
                }
            }
        }
    }

    pub async fn next_event(&mut self) -> Option<SseEvent> {
        loop {
            match self.next_frame().await? {
                SseFrame::Comment => continue,
                SseFrame::Event(event) => return Some(event),
            }
        }
    }
}

fn parse_frame(block: &str) -> SseFrame {
    let mut id = None;
    let mut event = None;
    let mut data = String::new();
    let mut has_data = false;
    for line in block.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with(':') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("id:") {
            id = rest.trim().parse().ok();
        } else if let Some(rest) = line.strip_prefix("event:") {
            event = Some(rest.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix("data:") {
            let rest = rest.strip_prefix(' ').unwrap_or(rest);
            if has_data {
                data.push('\n');
            }
            data.push_str(rest);
            has_data = true;
        }
    }
    if !has_data && event.is_none() {
        return SseFrame::Comment;
    }
    let data: Value = serde_json::from_str(&data).expect("SSE data is JSON");
    SseFrame::Event(SseEvent {
        id,
        event: event.unwrap_or_default(),
        data,
    })
}

/// A manual trigger feeding a Set step that writes `greeting` from `value`.
pub fn set_workflow(name: &str, value: &str) -> Workflow {
    use ironpipe_core::{NodeSpec, testkit::WorkflowBuilder};
    WorkflowBuilder::new(name)
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(
            NodeSpec::new("set", "logic.set").with_params(serde_json::json!({
                "mode": "add_replace",
                "fields": [{ "path": "greeting", "type": "string", "value": value }]
            })),
        )
        .edge("start", "set")
        .build()
}

/// A manual trigger feeding an HTTP Request step that calls `url`.
pub fn http_workflow(name: &str, url: &str) -> Workflow {
    use ironpipe_core::{NodeSpec, testkit::WorkflowBuilder};
    WorkflowBuilder::new(name)
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(
            NodeSpec::new("call", "action.http").with_params(serde_json::json!({
                "method": "GET",
                "url": url
            })),
        )
        .edge("start", "call")
        .build()
}

/// A local HTTP endpoint that holds one request until released, for active-run tests.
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
