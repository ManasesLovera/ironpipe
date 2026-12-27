//! A server with real state over SQLite in a temporary directory, and a mock AI server.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use ironpipe_core::{
    AgentWorkflowError, AgentWorkflowRequest, AgentWorkflowRunner, Item, testkit::FakeClock,
};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
pub const AI_KEY: &str = "ai-key-very-secret";

/// Answers workflow tools with one item that echoes the arguments.
#[derive(Default)]
pub struct Runner(pub Mutex<Vec<AgentWorkflowRequest>>);

#[async_trait]
impl AgentWorkflowRunner for Runner {
    async fn run_workflow(
        &self,
        request: AgentWorkflowRequest,
    ) -> Result<Vec<Item>, AgentWorkflowError> {
        let item = Item::new(request.arguments.clone());
        self.0.lock().unwrap().push(request);
        Ok(vec![item])
    }
}

pub struct TestApp {
    _dir: TempDir,
    pub state: AppState,
    pub clock: Arc<FakeClock>,
    origin: String,
    cookie: String,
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
        let origin = config.public_url.as_str().trim_end_matches('/').to_owned();
        let clock = Arc::new(FakeClock::default());
        let state = AppState::open_with(
            config,
            OpenOptions {
                clock: Some(clock.clone()),
                env_key: Some(TEST_KEY.to_owned()),
                store: None,
            },
        )
        .await
        .unwrap();
        let mut app = Self {
            _dir: dir,
            state,
            clock,
            origin,
            cookie: String::new(),
        };
        let response = app
            .send(
                Method::POST,
                "/api/setup",
                &[],
                Some(json!({
                    "full_name": "Ada Lovelace", "email": "ada@example.com",
                    "password": "correct horse battery", "timezone": "UTC",
                })),
            )
            .await;
        assert_eq!(response.status, StatusCode::OK, "{}", response.text);
        app.cookie = response.headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        app
    }

    pub fn with_runner(mut self, runner: Arc<Runner>) -> Self {
        self.state = self.state.with_agent_workflow_runner(runner);
        self
    }

    pub fn router(&self) -> Router {
        app(self.state.clone())
    }

    pub async fn raw(
        &self,
        method: Method,
        path: &str,
        headers: &[(HeaderName, String)],
        body: Option<Vec<u8>>,
    ) -> axum::response::Response {
        let mut builder = Request::builder().method(method).uri(path);
        if body.is_some() {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
        }
        for (name, value) in headers {
            builder = builder.header(name, HeaderValue::from_str(value).unwrap());
        }
        let request = builder
            .body(body.map_or_else(Body::empty, Body::from))
            .unwrap();
        self.router().oneshot(request).await.unwrap()
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        headers: &[(HeaderName, String)],
        body: Option<Value>,
    ) -> Reply {
        let body = body.map(|body| body.to_string().into_bytes());
        Reply::read(self.raw(method, path, headers, body).await).await
    }

    /// The headers of the signed-in owner's browser.
    pub fn owner(&self) -> Vec<(HeaderName, String)> {
        vec![
            (header::COOKIE, self.cookie.clone()),
            (header::ORIGIN, self.origin.clone()),
        ]
    }

    pub async fn api(&self, method: Method, path: &str, body: Option<Value>) -> Reply {
        self.send(method, path, &self.owner(), body).await
    }

    pub async fn get(&self, path: &str) -> Value {
        let reply = self.api(Method::GET, path, None).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.text);
        reply.json
    }

    pub async fn post(&self, path: &str, body: Value) -> Value {
        let reply = self.api(Method::POST, path, Some(body)).await;
        assert!(
            reply.status.is_success(),
            "{}: {}",
            reply.status,
            reply.text
        );
        reply.json
    }

    pub async fn credential(&self, kind: &str, data: Value) -> String {
        let body = json!({ "name": format!("{kind} key"), "type": kind, "data": data });
        self.post("/api/credentials", body).await["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    pub async fn agent(&self, name: &str) -> Value {
        self.post("/api/agents", json!({ "name": name })).await
    }

    /// An agent answered by `server`, with the `api` channel on.
    pub async fn ready_agent(&self, server: &MockServer) -> Value {
        let credential = self
            .credential("ai", json!({ "base_url": server.uri(), "api_key": AI_KEY }))
            .await;
        let mut agent = self.agent("Helper").await;
        agent["model"]["primary"] = json!({ "credential_id": credential, "model": "test-model" });
        agent["channels"] = json!([{ "kind": "api", "enabled": true, "config": {} }]);
        let saved = self.save(&agent).await;
        assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
        saved.json
    }

    /// Saves an agent detail as the editor does.
    pub async fn save(&self, detail: &Value) -> Reply {
        let mut body = detail.clone();
        for key in ["id", "created_at", "updated_at", "knowledge", "usage"] {
            body.as_object_mut().unwrap().remove(key);
        }
        let path = format!("/api/agents/{}", id(detail));
        self.api(Method::PUT, &path, Some(body)).await
    }

    /// A new API token as a header.
    pub async fn bearer(&self) -> Vec<(HeaderName, String)> {
        let created = self.post("/api/tokens", json!({ "name": "client" })).await;
        let value = created["value"].as_str().unwrap();
        vec![(header::AUTHORIZATION, format!("Bearer {value}"))]
    }
}

pub fn id(value: &Value) -> &str {
    value["id"].as_str().unwrap()
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub text: String,
    pub json: Value,
}

impl Reply {
    async fn read(response: axum::response::Response) -> Self {
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let json = serde_json::from_str(&text).unwrap_or(Value::Null);
        Self {
            status,
            headers,
            text,
            json,
        }
    }

    /// The JSON of every `data:` line, without `[DONE]`.
    pub fn events(&self) -> Vec<Value> {
        self.text
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter(|data| *data != "[DONE]")
            .map(|data| serde_json::from_str(data).unwrap())
            .collect()
    }

    pub fn issue_paths(&self) -> Vec<&str> {
        self.json["error"]["issues"]
            .as_array()
            .map(|issues| issues.iter().filter_map(|i| i["path"].as_str()).collect())
            .unwrap_or_default()
    }
}

/// A mock AI server that gives the replies in order, then repeats the last.
pub async fn model(replies: Vec<ResponseTemplate>) -> MockServer {
    let server = MockServer::start().await;
    let last = replies.len().saturating_sub(1);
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

/// The request bodies the mock AI server received.
pub async fn requests(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| serde_json::from_slice(&request.body).unwrap())
        .collect()
}

fn sse(chunks: &[Value]) -> ResponseTemplate {
    let mut body: String = chunks
        .iter()
        .map(|chunk| format!("data: {chunk}\n\n"))
        .collect();
    body.push_str("data: [DONE]\n\n");
    ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
}

fn chunks(delta: Value) -> ResponseTemplate {
    sse(&[
        json!({ "model": "test-model", "choices": [{ "index": 0, "delta": delta }] }),
        json!({ "choices": [], "usage": { "prompt_tokens": 10, "completion_tokens": 5 } }),
    ])
}

/// A streamed text reply using 10 input and 5 output tokens.
pub fn say(text: &str) -> ResponseTemplate {
    chunks(json!({ "content": text }))
}

/// A streamed request for one tool.
pub fn call(name: &str, arguments: &str) -> ResponseTemplate {
    chunks(json!({ "tool_calls": [
        { "index": 0, "id": "call_1", "function": { "name": name, "arguments": arguments } }
    ] }))
}
