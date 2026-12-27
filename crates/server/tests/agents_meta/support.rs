//! A server over SQLite, a mock AI server, and a mock Graph API.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use axum::{
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use hmac::{Hmac, KeyInit, Mac};
use http_body_util::BodyExt;
use ironpipe_core::{
    AgentId, AgentMessage,
    store::{AgentSessionStore, AgentStore, SessionFilter, SettingsStore, Store},
    testkit::FakeClock,
};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use ironpipe_store::SqliteStore;
use serde_json::{Value, json};
use sha2::Sha256;
use tempfile::TempDir;
use tower::ServiceExt;
use wiremock::{Mock, MockServer, Request as WireRequest, ResponseTemplate, matchers::method};

const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
pub const AI_KEY: &str = "ai-key-very-secret";
pub const ACCESS_TOKEN: &str = "access-token-very-secret";
pub const VERIFY_TOKEN: &str = "verify token&very=secret";
pub const APP_SECRET: &str = "app-secret-very-secret";
pub const WHATSAPP: &str = "whatsapp_cloud";
pub const INSTAGRAM: &str = "instagram";

/// A model that answers `re: <input>`. Inputs with `slow` wait, `long` gets a reply of
/// several chunks, and `break` fails.
fn answer(request: &WireRequest) -> ResponseTemplate {
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    let input = body["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap()
        .to_owned();
    if input.contains("break") {
        return ResponseTemplate::new(400);
    }
    let text = if input.contains("long") {
        format!("{}.\n\n{}", "a".repeat(900), "b".repeat(900))
    } else {
        format!("re: {input}")
    };
    let delta = json!({ "model": "m", "choices": [{ "index": 0, "delta": { "content": text } }] });
    let reply = ResponseTemplate::new(200).set_body_raw(
        format!("data: {delta}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    );
    if input.contains("slow") {
        reply.set_delay(Duration::from_millis(500))
    } else {
        reply
    }
}

pub struct TestApp {
    _dir: TempDir,
    pub state: AppState,
    pub store: Arc<SqliteStore>,
    pub model: MockServer,
    pub graph: MockServer,
    origin: String,
    cookie: String,
}

/// A channel of an agent.
pub struct Channel {
    pub agent_id: AgentId,
    pub path: String,
}

impl TestApp {
    pub async fn new() -> Self {
        Self::with_graph_status(200).await
    }

    /// An app whose Graph API answers every send with `status`.
    pub async fn with_graph_status(status: u16) -> Self {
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
        let store = Arc::new(
            SqliteStore::open(&dir.path().join("test.db"))
                .await
                .unwrap(),
        );
        let state = AppState::open_with(
            config,
            OpenOptions {
                clock: Some(Arc::new(FakeClock::default())),
                env_key: Some(TEST_KEY.to_owned()),
                store: Some(store.clone() as Arc<dyn Store>),
            },
        )
        .await
        .unwrap();
        let model = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(answer)
            .mount(&model)
            .await;
        let graph = MockServer::start().await;
        Mock::given(method("POST"))
            // An error body that quotes the token must not be kept.
            .respond_with(ResponseTemplate::new(status).set_body_string(ACCESS_TOKEN))
            .mount(&graph)
            .await;
        store
            .set_settings(BTreeMap::from([(
                "meta.api_base".to_owned(),
                json!(format!("{}/", graph.uri())),
            )]))
            .await
            .unwrap();
        let mut this = Self {
            _dir: dir,
            state,
            store,
            model,
            graph,
            origin,
            cookie: String::new(),
        };
        let (status, headers, text) = this
            .api(
                Method::POST,
                "/api/setup",
                json!({
                    "full_name": "Ada Lovelace", "email": "ada@example.com",
                    "password": "correct horse battery", "timezone": "UTC",
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        this.cookie = headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        this
    }

    pub async fn request(&self, request: Request<Body>) -> (StatusCode, HeaderMap, String) {
        let response = app(self.state.clone()).oneshot(request).await.unwrap();
        let (status, headers) = (response.status(), response.headers().clone());
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            headers,
            String::from_utf8_lossy(&bytes).into_owned(),
        )
    }

    async fn api(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> (StatusCode, HeaderMap, String) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, &self.cookie)
            .header(header::ORIGIN, &self.origin)
            .body(Body::from(body.to_string()))
            .unwrap();
        self.request(request).await
    }

    async fn created(&self, method: Method, path: &str, body: Value) -> Value {
        let (status, _, text) = self.api(method, path, body).await;
        assert!(status.is_success(), "{status}: {text}");
        serde_json::from_str(&text).unwrap()
    }

    /// An agent with one enabled or disabled channel of `kind`.
    pub async fn channel(&self, kind: &str, enabled: bool) -> Channel {
        let ai = self
            .created(
                Method::POST,
                "/api/credentials",
                json!({ "name": format!("ai {kind}"), "type": "ai",
                        "data": { "base_url": self.model.uri(), "api_key": AI_KEY } }),
            )
            .await;
        let mut data = json!({
            "access_token": ACCESS_TOKEN,
            "verify_token": VERIFY_TOKEN,
            "app_secret": APP_SECRET,
        });
        let account = if kind == WHATSAPP {
            ("phone_number_id", "100")
        } else {
            ("ig_user_id", "200")
        };
        data[account.0] = json!(account.1);
        let meta = self
            .created(
                Method::POST,
                "/api/credentials",
                json!({ "name": format!("meta {kind}"), "type": kind, "data": data }),
            )
            .await;
        let mut agent = self
            .created(Method::POST, "/api/agents", json!({ "name": kind }))
            .await;
        agent["model"]["primary"] = json!({ "credential_id": ai["id"], "model": "m" });
        agent["channels"] = json!([{ "kind": kind, "enabled": enabled,
            "config": { "credential_id": meta["id"] } }]);
        let id = agent["id"].as_str().unwrap().to_owned();
        for key in ["id", "created_at", "updated_at", "knowledge", "usage"] {
            agent.as_object_mut().unwrap().remove(key);
        }
        self.created(Method::PUT, &format!("/api/agents/{id}"), agent)
            .await;
        let agent_id: AgentId = id.parse().unwrap();
        let stored = self.store.get_agent(agent_id).await.unwrap().unwrap();
        Channel {
            agent_id,
            path: format!("/agent-hook/{}", stored.channels[0].id),
        }
    }

    /// Posts a body with the given signature header.
    pub async fn deliver_raw(
        &self,
        channel: &Channel,
        body: Vec<u8>,
        signature: Option<&str>,
    ) -> (StatusCode, HeaderMap, String) {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(&channel.path)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(signature) = signature {
            request = request.header("x-hub-signature-256", signature);
        }
        self.request(request.body(Body::from(body)).unwrap()).await
    }

    /// Posts a signed payload and expects 200.
    pub async fn deliver(&self, channel: &Channel, payload: &Value) {
        let body = payload.to_string().into_bytes();
        let signature = sign(&body);
        let (status, _, text) = self.deliver_raw(channel, body, Some(&signature)).await;
        assert_eq!(status, StatusCode::OK, "{text}");
    }

    /// Waits for `count` sends and returns their bodies.
    pub async fn sends(&self, count: usize) -> Vec<Value> {
        for _ in 0..500 {
            let requests = self.graph.received_requests().await.unwrap();
            if requests.len() >= count {
                return requests
                    .iter()
                    .map(|request| serde_json::from_slice(&request.body).unwrap())
                    .collect();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the Graph API did not receive {count} requests");
    }

    /// The request bodies the model received.
    pub async fn prompts(&self) -> Vec<Value> {
        self.model
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect()
    }

    /// Every session of the agent as `(channel, key, messages)`.
    pub async fn sessions(&self, channel: &Channel) -> Vec<(String, String, Vec<AgentMessage>)> {
        let filter = SessionFilter {
            limit: 50,
            ..SessionFilter::default()
        };
        let page = self
            .store
            .list_agent_sessions(channel.agent_id, &filter)
            .await
            .unwrap();
        let mut sessions = Vec::new();
        for view in page.sessions {
            let value = serde_json::to_value(&view).unwrap();
            let id = value["id"].as_str().unwrap().parse().unwrap();
            let messages = self
                .store
                .list_agent_messages(channel.agent_id, id, None)
                .await
                .unwrap();
            sessions.push((
                value["channel"].as_str().unwrap().to_owned(),
                value["session_key"].as_str().unwrap().to_owned(),
                messages,
            ));
        }
        sessions
    }
}

pub fn sign(body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(APP_SECRET.as_bytes()).unwrap();
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

/// A WhatsApp webhook with these entries of `value.messages`.
pub fn whatsapp(messages: Value) -> Value {
    json!({ "object": "whatsapp_business_account", "entry": [{ "id": "waba", "changes": [{
        "field": "messages",
        "value": {
            "messaging_product": "whatsapp",
            "metadata": { "display_phone_number": "15550000000", "phone_number_id": "100" },
            "messages": messages,
        },
    }] }] })
}

pub fn wa_text(id: &str, from: &str, body: &str) -> Value {
    json!({ "from": from, "id": id, "type": "text", "text": { "body": body } })
}

/// An Instagram webhook with these `messaging` events.
pub fn instagram(events: Value) -> Value {
    json!({ "object": "instagram", "entry": [{ "id": "200", "messaging": events }] })
}

pub fn ig_event(sender: &str, message: Value) -> Value {
    json!({ "sender": { "id": sender }, "recipient": { "id": "200" }, "message": message })
}
