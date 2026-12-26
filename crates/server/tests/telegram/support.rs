//! Shared support for the Telegram service tests: a server over an in-memory store,
//! log capture, and the mock Telegram Bot API server.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use axum::{
    Router,
    body::Body,
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode,
        header::{CONTENT_TYPE, ORIGIN, SET_COOKIE},
    },
};
use http_body_util::BodyExt;
use ironpipe_core::store::{RunFilter, RunStore, RunSummary, SettingsStore};
use ironpipe_core::testkit::{FakeClock, MemoryStore};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use wiremock::{
    Mock, MockServer, Request as WireRequest, Respond, ResponseTemplate, matchers::any,
};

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
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load_sources(
            ConfigOverrides {
                data_dir: Some(dir.path().to_path_buf()),
                ..ConfigOverrides::default()
            },
            &|_| None,
            &dir.path().join("ironpipe.toml"),
            false,
        )
        .unwrap();
        let clock = Arc::new(FakeClock::default());
        let store = Arc::new(MemoryStore::new());
        let state = AppState::open_with(
            config.clone(),
            OpenOptions {
                clock: Some(clock.clone()),
                env_key: Some(TEST_KEY.to_owned()),
                store: Some(store.clone() as Arc<dyn ironpipe_core::store::Store>),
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

    /// Builds a new state sharing this app's store, key, and clock, as after a restart.
    pub async fn reopen_state(&self) -> AppState {
        AppState::open_with(
            self.config.clone(),
            OpenOptions {
                clock: Some(self.clock.clone()),
                env_key: Some(TEST_KEY.to_owned()),
                store: Some(self.store.clone() as Arc<dyn ironpipe_core::store::Store>),
            },
        )
        .await
        .unwrap()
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

    pub async fn set_setting(&self, key: &str, value: Value) {
        self.store
            .set_settings(BTreeMap::from([(key.to_owned(), value)]))
            .await
            .unwrap();
    }

    pub async fn get_setting(&self, key: &str) -> Option<Value> {
        self.store.get_setting(key).await.unwrap()
    }

    pub async fn create_bot_credential(&self, cookie: &str, token: &str) -> String {
        let response = self
            .call(Method::POST, "/api/credentials")
            .session(cookie)
            .json(json!({ "name": "Bot", "type": "telegram", "data": { "token": token } }))
            .send()
            .await;
        assert_eq!(response.status, StatusCode::CREATED, "{}", response.text);
        response.json["id"].as_str().unwrap().to_owned()
    }

    pub async fn update_bot_credential(&self, cookie: &str, id: &str, token: &str) {
        let response = self
            .call(Method::PUT, &format!("/api/credentials/{id}"))
            .session(cookie)
            .json(json!({
                "name": "Bot",
                "type": "telegram",
                "data": { "token": token }
            }))
            .send()
            .await;
        assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    }

    pub async fn delete_bot_credential(&self, cookie: &str, id: &str) {
        let response = self
            .call(
                Method::DELETE,
                &format!("/api/credentials/{id}?confirm=true"),
            )
            .session(cookie)
            .send()
            .await;
        assert_eq!(response.status, StatusCode::NO_CONTENT, "{}", response.text);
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

    pub async fn publish(&self, cookie: &str, id: &str, name: &str) {
        let response = self
            .call(Method::POST, &format!("/api/workflows/{id}/publish"))
            .session(cookie)
            .json(json!({ "name": name }))
            .send()
            .await;
        assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    }

    pub async fn unpublish(&self, cookie: &str, id: &str) {
        let response = self
            .call(Method::POST, &format!("/api/workflows/{id}/unpublish"))
            .session(cookie)
            .send()
            .await;
        assert_eq!(response.status, StatusCode::NO_CONTENT, "{}", response.text);
    }

    pub async fn runs(&self) -> Vec<RunSummary> {
        self.store
            .list_runs(&RunFilter {
                limit: 100,
                ..RunFilter::default()
            })
            .await
            .unwrap()
            .runs
    }

    pub async fn setup(&self) -> String {
        let response = self
            .call(Method::POST, "/api/setup")
            .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": "correct horse battery", "timezone": "UTC" }))
            .send()
            .await;
        assert_eq!(response.status, StatusCode::OK, "{}", response.text);
        response.set_cookie_cookie().unwrap()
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
}

pub struct Running {
    shutdown: CancellationToken,
    handle: JoinHandle<std::io::Result<()>>,
}

impl Running {
    pub async fn stop(self) {
        self.shutdown.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(5), self.handle)
            .await
            .expect("the server stops")
            .unwrap()
            .unwrap();
    }
}

/// Starts the server and its background services in the current runtime.
pub async fn run_server(state: AppState) -> Running {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let shutdown = CancellationToken::new();
    let handle = tokio::spawn(ironpipe_server::run(state, listener, shutdown.clone()));
    Running { shutdown, handle }
}

pub fn trigger_workflow(
    name: &str,
    credential_id: &str,
    allowed_chats: &str,
    commands: &str,
) -> Value {
    json!({
        "format": 1,
        "name": name,
        "settings": {
            "timezone": "UTC",
            "timeout_ms": 300000,
            "error_workflow": null,
            "save_runs": "all"
        },
        "nodes": [{
            "id": "bot",
            "type": "trigger.telegram",
            "type_version": 1,
            "name": "Bot",
            "position": { "x": 0.0, "y": 0.0 },
            "params": {
                "credential": credential_id,
                "allowed_chats": allowed_chats,
                "commands": commands
            }
        }],
        "edges": []
    })
}

pub fn update(update_id: i64, chat_id: i64, text: &str) -> Value {
    json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "date": 1_700_000_000,
            "chat": { "id": chat_id, "type": "private" },
            "from": { "id": 7, "is_bot": false, "first_name": "Ana", "username": "ana" },
            "text": text
        }
    })
}

pub fn ok_updates(updates: Vec<Value>) -> Value {
    json!({ "ok": true, "result": updates })
}

// ---------------------------------------------------------------------------
// Log capture

#[derive(Clone, Default)]
pub struct LogBuffer {
    state: Arc<LogState>,
}

#[derive(Default)]
struct LogState {
    text: Mutex<String>,
    notify: Notify,
}

impl LogBuffer {
    pub fn text(&self) -> String {
        self.state.text.lock().unwrap().clone()
    }

    pub async fn wait_for(&self, needle: &str) {
        let needle_owned = needle.to_owned();
        let wait = async {
            loop {
                let notified = self.state.notify.notified();
                if self.state.text.lock().unwrap().contains(&needle_owned) {
                    return;
                }
                notified.await;
            }
        };
        if tokio::time::timeout(std::time::Duration::from_secs(5), wait)
            .await
            .is_err()
        {
            panic!("the logs never contained {needle:?}:\n{}", self.text());
        }
    }
}

pub struct LogStream {
    state: Arc<LogState>,
}

impl std::io::Write for LogStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        self.state.text.lock().unwrap().push_str(&text);
        self.state.notify.notify_waiters();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
    type Writer = LogStream;

    fn make_writer(&'a self) -> Self::Writer {
        LogStream {
            state: Arc::clone(&self.state),
        }
    }
}

static LOGS: OnceLock<LogBuffer> = OnceLock::new();

/// Installs the test log subscriber once and returns the shared buffer.
pub fn logs() -> LogBuffer {
    LOGS.get_or_init(|| {
        let buffer = LogBuffer::default();
        let _ = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(buffer.clone())
            .try_init();
        buffer
    })
    .clone()
}

// ---------------------------------------------------------------------------
// Mock Telegram Bot API server

#[derive(Debug, Clone, PartialEq)]
pub struct MockCall {
    pub method: String,
    pub body: Value,
    pub offset: Option<i64>,
}

#[derive(Default)]
struct BotState {
    updates: Vec<Value>,
    scripted: VecDeque<(u16, Value)>,
    calls: Vec<MockCall>,
}

pub struct MockTelegram {
    server: MockServer,
    state: Arc<Mutex<HashMap<String, BotState>>>,
    notify: Arc<Notify>,
}

struct MockResponder {
    state: Arc<Mutex<HashMap<String, BotState>>>,
    notify: Arc<Notify>,
}

impl Respond for MockResponder {
    fn respond(&self, request: &WireRequest) -> ResponseTemplate {
        let path = request.url.path().trim_matches('/');
        let mut segments = path.split('/');
        let bot = segments.next().unwrap_or_default();
        let method = segments.next().unwrap_or_default();
        let token = bot.strip_prefix("bot").unwrap_or_default();
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let template = {
            let mut all = self.state.lock().unwrap();
            let Some(bot) = all.get_mut(token) else {
                return ResponseTemplate::new(401).set_body_json(json!({
                    "ok": false,
                    "error_code": 401,
                    "description": "Unauthorized"
                }));
            };
            match method {
                "getUpdates" => {
                    let offset = body.get("offset").and_then(Value::as_i64);
                    bot.calls.push(MockCall {
                        method: "getUpdates".into(),
                        body: body.clone(),
                        offset,
                    });
                    if let Some((status, reply)) = bot.scripted.pop_front() {
                        ResponseTemplate::new(status).set_body_json(reply)
                    } else {
                        let updates: Vec<Value> = bot
                            .updates
                            .iter()
                            .filter(|update| {
                                update
                                    .get("update_id")
                                    .and_then(Value::as_i64)
                                    .is_none_or(|id| offset.is_none_or(|offset| id >= offset))
                            })
                            .cloned()
                            .collect();
                        ResponseTemplate::new(200).set_body_json(ok_updates(updates))
                    }
                }
                "sendMessage" => {
                    bot.calls.push(MockCall {
                        method: "sendMessage".into(),
                        body,
                        offset: None,
                    });
                    ResponseTemplate::new(200).set_body_json(json!({
                        "ok": true,
                        "result": { "message_id": 1 }
                    }))
                }
                _ => ResponseTemplate::new(404).set_body_json(json!({
                    "ok": false,
                    "error_code": 404,
                    "description": "Not Found"
                })),
            }
        };
        self.notify.notify_waiters();
        template
    }
}

impl MockTelegram {
    pub async fn start() -> Self {
        let server = MockServer::start().await;
        let state: Arc<Mutex<HashMap<String, BotState>>> = Arc::default();
        let notify = Arc::new(Notify::new());
        Mock::given(any())
            .respond_with(MockResponder {
                state: Arc::clone(&state),
                notify: Arc::clone(&notify),
            })
            .mount(&server)
            .await;
        Self {
            server,
            state,
            notify,
        }
    }

    pub fn uri(&self) -> String {
        self.server.uri()
    }

    pub fn add_bot(&self, token: &str) {
        self.state
            .lock()
            .unwrap()
            .entry(token.to_owned())
            .or_default();
    }

    pub fn push_updates(&self, token: &str, updates: Vec<Value>) {
        self.state
            .lock()
            .unwrap()
            .entry(token.to_owned())
            .or_default()
            .updates
            .extend(updates);
        self.notify.notify_waiters();
    }

    pub fn script(&self, token: &str, status: u16, body: Value) {
        self.state
            .lock()
            .unwrap()
            .entry(token.to_owned())
            .or_default()
            .scripted
            .push_back((status, body));
    }

    pub fn calls(&self, token: &str) -> Vec<MockCall> {
        self.state
            .lock()
            .unwrap()
            .get(token)
            .map(|bot| bot.calls.clone())
            .unwrap_or_default()
    }

    pub async fn wait_for_calls(&self, token: &str, count: usize) {
        let wait = async {
            loop {
                let notified = self.notify.notified();
                let len = self
                    .state
                    .lock()
                    .unwrap()
                    .get(token)
                    .map(|bot| bot.calls.len())
                    .unwrap_or(0);
                if len >= count {
                    return;
                }
                notified.await;
            }
        };
        if tokio::time::timeout(std::time::Duration::from_secs(5), wait)
            .await
            .is_err()
        {
            panic!(
                "the mock Telegram server never received {count} requests; it saw {}",
                self.calls(token).len()
            );
        }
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
                if name == "ironpipe_session" && !value.is_empty() {
                    Some(value.to_owned())
                } else {
                    None
                }
            })
    }
}
