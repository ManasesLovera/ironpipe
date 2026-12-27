//! A running server with a fake WhatsApp transport, a fake clock, and a mock model.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use chrono::{DateTime, TimeDelta, Utc};
use http_body_util::BodyExt;
use ironpipe_core::{
    AgentMessage, Clock, SessionView,
    store::{AgentSessionStore, SessionFilter, Store},
    testkit::FakeClock,
};
use ironpipe_server::{
    AppState, Config, ConfigOverrides, OpenOptions, WhatsAppWebConnection, WhatsAppWebError,
    WhatsAppWebEvent, WhatsAppWebMessage, WhatsAppWebMode, WhatsAppWebTransport, app,
};
use ironpipe_store::SqliteStore;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
pub const CHAT: &str = "15550001@s.whatsapp.net";
pub const ME: &str = "15559999@s.whatsapp.net";

/// 2026-01-01T00:00:00Z plus the given seconds.
pub fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_767_225_600, 0).unwrap() + TimeDelta::seconds(seconds)
}

/// One connection the service opened.
pub struct FakeConnection {
    pub mode: WhatsAppWebMode,
    pub session: PathBuf,
    events: mpsc::UnboundedSender<WhatsAppWebEvent>,
    sent: Mutex<Vec<(String, String)>>,
    pub closed: AtomicBool,
    pub logged_out: AtomicBool,
    pub fail_send: AtomicBool,
}

impl FakeConnection {
    pub async fn emit(&self, event: WhatsAppWebEvent) {
        // Like a real scan, pairing leaves credentials in the session file.
        if event == WhatsAppWebEvent::Paired {
            std::fs::write(&self.session, b"paired").unwrap();
        }
        self.events.send(event).expect("the service listens");
    }

    pub async fn connected(&self) {
        self.emit(WhatsAppWebEvent::Connected { me: ME.to_owned() })
            .await;
    }

    pub async fn text(&self, id: &str, chat: &str, text: &str) {
        self.message(id, chat, false, Some(text)).await;
    }

    pub async fn message(&self, id: &str, chat: &str, from_me: bool, text: Option<&str>) {
        self.emit(WhatsAppWebEvent::Message(WhatsAppWebMessage {
            id: id.to_owned(),
            chat: chat.to_owned(),
            from_me,
            text: text.map(str::to_owned),
        }))
        .await;
    }

    pub fn sent(&self) -> Vec<(String, String)> {
        self.sent.lock().unwrap().clone()
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

struct Shared(Arc<FakeConnection>);

#[async_trait]
impl WhatsAppWebConnection for Shared {
    async fn send_text(&self, chat: &str, text: &str) -> Result<(), WhatsAppWebError> {
        if self.0.is_closed() || self.0.fail_send.load(Ordering::SeqCst) {
            return Err(WhatsAppWebError::Request);
        }
        let sent = (chat.to_owned(), text.to_owned());
        self.0.sent.lock().unwrap().push(sent);
        Ok(())
    }

    async fn logout(&self) -> Result<(), WhatsAppWebError> {
        self.0.logged_out.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn close(&self) {
        self.0.closed.store(true, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub struct FakeTransport {
    connections: Mutex<Vec<Arc<FakeConnection>>>,
    /// Attempts that fail before the next one succeeds.
    pub failures: AtomicUsize,
    pub attempts: AtomicUsize,
}

impl FakeTransport {
    pub fn count(&self) -> usize {
        self.connections.lock().unwrap().len()
    }

    /// Waits for the connection with this position.
    pub async fn connection(&self, position: usize) -> Arc<FakeConnection> {
        until("a connection", async || {
            self.connections.lock().unwrap().get(position).cloned()
        })
        .await
    }
}

#[async_trait]
impl WhatsAppWebTransport for FakeTransport {
    async fn connect(
        &self,
        session: &Path,
        mode: WhatsAppWebMode,
    ) -> Result<
        (
            Arc<dyn WhatsAppWebConnection>,
            mpsc::UnboundedReceiver<WhatsAppWebEvent>,
        ),
        WhatsAppWebError,
    > {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        let fails = self
            .failures
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1));
        if fails.is_ok() {
            return Err(WhatsAppWebError::Connect);
        }
        if mode == WhatsAppWebMode::Resume && std::fs::metadata(session).unwrap().len() == 0 {
            return Err(WhatsAppWebError::NotPaired);
        }
        let (events, receiver) = mpsc::unbounded_channel();
        let connection = Arc::new(FakeConnection {
            mode,
            session: session.to_path_buf(),
            events,
            sent: Mutex::default(),
            closed: AtomicBool::new(false),
            logged_out: AtomicBool::new(false),
            fail_send: AtomicBool::new(false),
        });
        let mut connections = self.connections.lock().unwrap();
        assert!(
            connections
                .iter()
                .all(|old| old.is_closed() || old.session != session),
            "two clients opened one session"
        );
        connections.push(Arc::clone(&connection));
        Ok((Arc::new(Shared(connection)), receiver))
    }
}

/// A fake clock that records the deadlines services sleep until.
#[derive(Debug)]
pub struct RecordingClock {
    pub fake: FakeClock,
    deadlines: Mutex<Vec<DateTime<Utc>>>,
}

impl RecordingClock {
    pub async fn slept_until(&self, deadline: DateTime<Utc>) {
        until("a sleep", async || {
            self.deadlines
                .lock()
                .unwrap()
                .contains(&deadline)
                .then_some(())
        })
        .await;
    }
}

#[async_trait]
impl Clock for RecordingClock {
    fn now(&self) -> DateTime<Utc> {
        self.fake.now()
    }

    async fn sleep_until(&self, deadline: DateTime<Utc>) {
        self.deadlines.lock().unwrap().push(deadline);
        self.fake.sleep_until(deadline).await;
    }
}

/// Polls until `check` returns a value, failing after a generous limit.
pub async fn until<T>(what: &str, mut check: impl AsyncFnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(value) = check().await {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

/// An agent with a WhatsApp Web channel.
pub struct Channel {
    pub agent: Value,
    pub agent_id: String,
    pub id: String,
}

impl Channel {
    pub fn path(&self, action: &str) -> String {
        format!(
            "/api/agents/{}/channels/{}/{action}",
            self.agent_id, self.id
        )
    }
}

pub struct TestApp {
    dir: TempDir,
    config: Config,
    state: AppState,
    pub store: Arc<SqliteStore>,
    pub clock: Arc<RecordingClock>,
    pub transport: Arc<FakeTransport>,
    cookie: String,
    shutdown: CancellationToken,
    server: Option<JoinHandle<std::io::Result<()>>>,
}

async fn open(
    config: &Config,
    dir: &TempDir,
    clock: &Arc<RecordingClock>,
    transport: &Arc<FakeTransport>,
) -> (AppState, Arc<SqliteStore>) {
    let store = Arc::new(SqliteStore::open(dir.path().join("test.db")).await.unwrap());
    let state = AppState::open_with(
        config.clone(),
        OpenOptions {
            clock: Some(clock.clone()),
            env_key: Some(TEST_KEY.to_owned()),
            store: Some(store.clone() as Arc<dyn Store>),
        },
    )
    .await
    .unwrap()
    .with_whatsapp_web_transport(transport.clone());
    (state, store)
}

async fn serve(state: &AppState) -> (CancellationToken, JoinHandle<std::io::Result<()>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let shutdown = CancellationToken::new();
    let server = tokio::spawn(ironpipe_server::run(
        state.clone(),
        listener,
        shutdown.clone(),
    ));
    (shutdown, server)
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
        let clock = Arc::new(RecordingClock {
            fake: FakeClock::new(at(0)),
            deadlines: Mutex::default(),
        });
        let transport = Arc::new(FakeTransport::default());
        let (state, store) = open(&config, &dir, &clock, &transport).await;
        let (shutdown, server) = serve(&state).await;
        let mut test = Self {
            dir,
            config,
            state,
            store,
            clock,
            transport,
            cookie: String::new(),
            shutdown,
            server: Some(server),
        };
        let body = json!({
            "full_name": "Ada Lovelace", "email": "ada@example.com",
            "password": "correct horse battery", "timezone": "UTC",
        });
        let (status, _, cookie) = test.raw(Method::POST, "/api/setup", Some(body)).await;
        assert!(status.is_success());
        test.cookie = cookie;
        test
    }

    async fn raw(
        &self,
        verb: Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value, String) {
        let origin = self.config.public_url.as_str().trim_end_matches('/');
        let request = Request::builder()
            .method(verb)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, origin)
            .header(header::COOKIE, &self.cookie)
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .unwrap();
        let response = app(self.state.clone()).oneshot(request).await.unwrap();
        let status = response.status();
        let cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().unwrap().split(';').next())
            .unwrap_or_default()
            .to_owned();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, value, cookie)
    }

    pub async fn call(&self, verb: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (status, value, _) = self.raw(verb, path, body).await;
        (status, value)
    }

    async fn ok(&self, verb: Method, path: &str, body: Option<Value>) -> Value {
        let (status, value) = self.call(verb, path, body).await;
        assert!(status.is_success(), "{path}: {status} {value}");
        value
    }

    pub fn sign_out(&mut self) {
        self.cookie.clear();
    }

    /// An agent with a model and a WhatsApp Web channel.
    pub async fn channel(&self, name: &str, model: &MockServer, enabled: bool) -> Channel {
        let body = json!({ "name": "ai key", "type": "ai",
            "data": { "base_url": model.uri(), "api_key": "test-key" } });
        let credential = self.ok(Method::POST, "/api/credentials", Some(body)).await;
        let body = json!({ "name": name });
        let mut agent = self.ok(Method::POST, "/api/agents", Some(body)).await;
        agent["model"]["primary"] =
            json!({ "credential_id": credential["id"], "model": "test-model" });
        agent["channels"] = json!([
            { "id": "00000000-0000-7000-8000-000000000000", "kind": "whatsapp_web",
              "enabled": enabled, "config": {} },
        ]);
        let agent = self.save(&agent).await;
        Channel {
            agent_id: agent["id"].as_str().unwrap().to_owned(),
            id: agent["channels"][0]["id"].as_str().unwrap().to_owned(),
            agent,
        }
    }

    pub async fn save(&self, detail: &Value) -> Value {
        let mut body = detail.clone();
        for key in ["id", "created_at", "updated_at", "knowledge", "usage"] {
            body.as_object_mut().unwrap().remove(key);
        }
        let path = format!("/api/agents/{}", detail["id"].as_str().unwrap());
        self.ok(Method::PUT, &path, Some(body)).await
    }

    pub async fn delete(&self, channel: &Channel) {
        let path = format!("/api/agents/{}", channel.agent_id);
        self.ok(Method::DELETE, &path, None).await;
    }

    pub async fn pair(&self, channel: &Channel) -> Value {
        self.ok(Method::POST, &channel.path("pair"), None).await
    }

    pub async fn logout(&self, channel: &Channel) -> Value {
        self.ok(Method::POST, &channel.path("logout"), None).await
    }

    pub async fn status(&self, channel: &Channel) -> Value {
        self.ok(Method::GET, &channel.path("status"), None).await
    }

    /// Waits for a status with this `key` value.
    pub async fn wait_status(&self, channel: &Channel, key: &str, value: Value) -> Value {
        until(&format!("{key} = {value}"), async || {
            let status = self.status(channel).await;
            (status[key] == value).then_some(status)
        })
        .await
    }

    /// Pairs and signs in. Returns the open connection.
    pub async fn online(&self, channel: &Channel) -> Arc<FakeConnection> {
        let position = self.transport.count();
        self.pair(channel).await;
        let connection = self.transport.connection(position).await;
        connection.emit(WhatsAppWebEvent::Paired).await;
        connection.connected().await;
        self.wait_status(channel, "state", json!("connected")).await;
        connection
    }

    pub fn session_dir(&self, channel: &Channel) -> PathBuf {
        self.dir
            .path()
            .join("agents/whatsapp-web")
            .join(&channel.id)
    }

    pub fn data_dir(&self) -> &Path {
        self.dir.path()
    }

    pub async fn wait_removed(&self, path: &Path) {
        until("removed files", async || (!path.exists()).then_some(())).await;
    }

    pub async fn stop(&mut self) {
        self.shutdown.cancel();
        if let Some(server) = self.server.take() {
            tokio::time::timeout(Duration::from_secs(10), server)
                .await
                .expect("the server stops")
                .unwrap()
                .unwrap();
        }
    }

    /// Stops, runs `between`, and starts a new server over the same data.
    pub async fn restart(&mut self, between: impl FnOnce(&Path)) {
        self.stop().await;
        between(self.dir.path());
        (self.state, self.store) =
            open(&self.config, &self.dir, &self.clock, &self.transport).await;
        let (shutdown, server) = serve(&self.state).await;
        self.shutdown = shutdown;
        self.server = Some(server);
    }

    pub async fn sessions(&self, channel: &Channel) -> Vec<SessionView> {
        let filter = SessionFilter {
            limit: 100,
            ..SessionFilter::default()
        };
        let id = channel.agent_id.parse().unwrap();
        let mut sessions = self
            .store
            .list_agent_sessions(id, &filter)
            .await
            .unwrap()
            .sessions;
        sessions.sort_by(|a, b| a.session_key.cmp(&b.session_key));
        sessions
    }

    pub async fn messages(&self, channel: &Channel) -> Vec<AgentMessage> {
        let mut messages = Vec::new();
        for session in self.sessions(channel).await {
            let id = channel.agent_id.parse().unwrap();
            messages.extend(
                self.store
                    .list_agent_messages(id, session.id, None)
                    .await
                    .unwrap(),
            );
        }
        messages
    }
}

/// A streamed text reply.
pub fn say(text: &str) -> ResponseTemplate {
    let chunk = json!({ "model": "test-model",
        "choices": [{ "index": 0, "delta": { "content": text } }] });
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

/// A mock AI server that gives the replies in order, then repeats the last.
pub async fn model(replies: Vec<ResponseTemplate>) -> MockServer {
    let server = MockServer::start().await;
    let last = replies.len() - 1;
    for (position, reply) in replies.into_iter().enumerate() {
        let mock = Mock::given(method("POST")).respond_with(reply);
        if position < last {
            mock.up_to_n_times(1).mount(&server).await;
        } else {
            mock.mount(&server).await;
        }
    }
    server
}
