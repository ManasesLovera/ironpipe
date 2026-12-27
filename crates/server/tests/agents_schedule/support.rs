//! A running server over SQLite with a fake clock and a mock AI server.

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
    AgentId, AgentMessage, Clock, SessionView,
    store::{AgentSessionStore, AgentStore, SessionFilter, Store},
    testkit::FakeClock,
};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use ironpipe_store::SqliteStore;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

/// 2026-01-01T00:00:00Z plus the given hours, minutes, and seconds.
pub fn at(hours: i64, minutes: i64, seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_767_225_600, 0).unwrap()
        + TimeDelta::seconds(hours * 3600 + minutes * 60 + seconds)
}

/// A fake clock that records the deadlines services sleep until.
#[derive(Debug)]
pub struct RecordingClock {
    pub fake: FakeClock,
    pub deadlines: Mutex<Vec<DateTime<Utc>>>,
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

pub struct TestApp {
    dir: TempDir,
    config: Config,
    pub state: AppState,
    pub store: Arc<SqliteStore>,
    pub clock: Arc<RecordingClock>,
    cookie: String,
    shutdown: CancellationToken,
    server: Option<JoinHandle<std::io::Result<()>>>,
}

async fn open(
    config: &Config,
    dir: &TempDir,
    clock: &Arc<RecordingClock>,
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
    .unwrap();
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
            fake: FakeClock::new(at(0, 0, 0)),
            deadlines: Mutex::default(),
        });
        let (state, store) = open(&config, &dir, &clock).await;
        let (shutdown, server) = serve(&state).await;
        let mut test = Self {
            dir,
            config,
            state,
            store,
            clock,
            cookie: String::new(),
            shutdown,
            server: Some(server),
        };
        let body = json!({
            "full_name": "Ada Lovelace", "email": "ada@example.com",
            "password": "correct horse battery", "timezone": "UTC",
        });
        test.cookie = test.send(Method::POST, "/api/setup", Some(body)).await.1;
        test
    }

    async fn send(&self, verb: Method, path: &str, body: Option<Value>) -> (Value, String) {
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
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            status.is_success() || status == StatusCode::NO_CONTENT,
            "{path}: {status} {text}"
        );
        (
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            cookie,
        )
    }

    /// An AI credential for a mock server.
    pub async fn credential(&self, server: &MockServer) -> String {
        let body = json!({ "name": "ai key", "type": "ai",
            "data": { "base_url": server.uri(), "api_key": "test-key" } });
        let created = self
            .send(Method::POST, "/api/credentials", Some(body))
            .await
            .0;
        created["id"].as_str().unwrap().to_owned()
    }

    /// Creates an agent with an enabled schedule.
    pub async fn agent(&self, name: &str, credential: &str, cron: &str, prompt: &str) -> Value {
        let body = json!({ "name": name });
        let mut agent = self.send(Method::POST, "/api/agents", Some(body)).await.0;
        agent["model"]["primary"] = json!({ "credential_id": credential, "model": "test-model" });
        agent["schedule"] = json!({ "enabled": true, "cron": cron, "prompt": prompt });
        self.save(&agent).await
    }

    pub async fn save(&self, detail: &Value) -> Value {
        let mut body = detail.clone();
        for key in ["id", "created_at", "updated_at", "knowledge", "usage"] {
            body.as_object_mut().unwrap().remove(key);
        }
        let path = format!("/api/agents/{}", detail["id"].as_str().unwrap());
        self.send(Method::PUT, &path, Some(body)).await.0
    }

    pub async fn delete(&self, agent: &Value) {
        let path = format!("/api/agents/{}", agent["id"].as_str().unwrap());
        self.send(Method::DELETE, &path, None).await;
    }

    pub async fn set_timezone(&self, timezone: &str) {
        let mut settings = self.send(Method::GET, "/api/settings", None).await.0;
        settings["timezone"] = json!(timezone);
        let body = json!({
            "timezone": settings["timezone"],
            "run_retention_days": settings["run_retention_days"],
            "public_url": settings["public_url"],
            "max_concurrent_runs": settings["max_concurrent_runs"],
        });
        self.send(Method::PUT, "/api/settings", Some(body)).await;
    }

    pub fn set_time(&self, time: DateTime<Utc>) {
        self.clock.fake.set(time);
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

    /// Starts a new server over the same database at `time`.
    pub async fn restart_at(&mut self, time: DateTime<Utc>) {
        self.stop().await;
        self.set_time(time);
        (self.state, self.store) = open(&self.config, &self.dir, &self.clock).await;
        let (shutdown, server) = serve(&self.state).await;
        self.shutdown = shutdown;
        self.server = Some(server);
    }

    pub async fn last_fired(&self, agent: &Value) -> Option<DateTime<Utc>> {
        self.store.schedule_last_fired(id(agent)).await.unwrap()
    }

    pub async fn wait_fired(&self, agent: &Value, time: DateTime<Utc>) {
        until("a saved fire time", async || {
            (self.last_fired(agent).await == Some(time)).then_some(())
        })
        .await;
    }

    /// Sessions, oldest first.
    pub async fn sessions(&self, agent: &Value) -> Vec<SessionView> {
        let filter = SessionFilter {
            limit: 100,
            ..SessionFilter::default()
        };
        let page = self
            .store
            .list_agent_sessions(id(agent), &filter)
            .await
            .unwrap();
        let mut sessions = page.sessions;
        sessions.sort_by(|a, b| a.session_key.cmp(&b.session_key));
        sessions
    }

    /// Waits until the session of a fire holds its reply, and returns its messages.
    pub async fn reply(&self, agent: &Value, fired: DateTime<Utc>) -> Vec<AgentMessage> {
        let key = key(agent, fired);
        until(&key, async || {
            let session = self
                .sessions(agent)
                .await
                .into_iter()
                .find(|session| session.session_key == key)?;
            let messages = self
                .store
                .list_agent_messages(id(agent), session.id, None)
                .await
                .unwrap();
            (messages.len() == 2).then_some(messages)
        })
        .await
    }

    pub async fn keys(&self, agent: &Value) -> Vec<String> {
        let sessions = self.sessions(agent).await;
        sessions.into_iter().map(|s| s.session_key).collect()
    }
}

pub fn id(agent: &Value) -> AgentId {
    agent["id"].as_str().unwrap().parse().unwrap()
}

pub fn key(agent: &Value, fired: DateTime<Utc>) -> String {
    format!(
        "schedule:{}:{}",
        agent["id"].as_str().unwrap(),
        fired.timestamp_millis()
    )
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
