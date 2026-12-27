use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use ironpipe_ai::agent::{AgentRuntime, TurnError, TurnEvent, TurnOutcome, TurnRequest};
use ironpipe_core::{
    Agent, AgentId, AgentMessage, AgentUsage, AgentWorkflowError, AgentWorkflowRequest,
    AgentWorkflowRunner, CancellationToken, Clock as _, Credential, CredentialError, CredentialId,
    CredentialResolver, Item, ModelChoice, Secret,
    store::{AgentSessionStore as _, AgentStore as _, AgentUsageStore as _, SessionFilter},
    testkit::{FakeClock, MemoryStore},
};
use serde_json::{Value, json};
use tokio::sync::Notify;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate, matchers::method};

pub const AI_KEY: &str = "ai-key-very-secret";
pub const EXA_KEY: &str = "exa-key-very-secret";

#[derive(Default)]
pub struct Credentials(Mutex<BTreeMap<String, Credential>>);

impl Credentials {
    pub fn add(&self, kind: &str, fields: &[(&str, &str)]) -> CredentialId {
        let id = CredentialId::new();
        self.0.lock().unwrap().insert(
            id.to_string(),
            Credential {
                id,
                name: "test".into(),
                credential_type: kind.into(),
                fields: fields
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), Secret::new(*value)))
                    .collect(),
            },
        );
        id
    }
}

#[async_trait]
impl CredentialResolver for Credentials {
    async fn get(&self, id: &str) -> Result<Credential, CredentialError> {
        self.0
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| CredentialError::NotFound(id.to_owned()))
    }
}

/// What the fake runner does with the next call.
pub enum Run {
    Items(Vec<Value>),
    Fail(&'static str),
    Hang,
}

#[derive(Default)]
pub struct Runner {
    pub script: Mutex<VecDeque<Run>>,
    pub requests: Mutex<Vec<AgentWorkflowRequest>>,
    pub started: Notify,
}

#[async_trait]
impl AgentWorkflowRunner for Runner {
    async fn run_workflow(
        &self,
        request: AgentWorkflowRequest,
    ) -> Result<Vec<Item>, AgentWorkflowError> {
        self.requests.lock().unwrap().push(request);
        self.started.notify_one();
        let next = self.script.lock().unwrap().pop_front();
        match next {
            Some(Run::Items(values)) => Ok(values
                .into_iter()
                .map(|value| serde_json::from_value(json!({ "json": value })).unwrap())
                .collect()),
            Some(Run::Fail(message)) => Err(AgentWorkflowError {
                message: message.into(),
            }),
            Some(Run::Hang) => std::future::pending().await,
            None => panic!("unexpected workflow run"),
        }
    }
}

/// Answers requests in order.
struct Sequence(Mutex<VecDeque<ResponseTemplate>>);

impl Respond for Sequence {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| ResponseTemplate::new(418))
    }
}

pub async fn server(replies: Vec<ResponseTemplate>) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(Sequence(Mutex::new(replies.into())))
        .mount(&server)
        .await;
    server
}

pub async fn bodies(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| serde_json::from_slice(&request.body).unwrap())
        .collect()
}

pub fn sse(chunks: &[Value]) -> ResponseTemplate {
    let mut body: String = chunks
        .iter()
        .map(|chunk| format!("data: {chunk}\n\n"))
        .collect();
    body.push_str("data: [DONE]\n\n");
    ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
}

pub fn delta(delta: Value) -> Value {
    json!({ "choices": [{ "index": 0, "delta": delta }] })
}

pub fn usage(prompt: u64, completion: u64) -> Value {
    json!({ "choices": [], "usage": { "prompt_tokens": prompt, "completion_tokens": completion } })
}

/// A streamed text reply using 10 input and 5 output tokens.
pub fn say(text: &str) -> ResponseTemplate {
    sse(&[delta(json!({ "content": text })), usage(10, 5)])
}

/// A streamed request for tools, as `(id, name, arguments)`.
pub fn call(calls: &[(&str, &str, &str)]) -> ResponseTemplate {
    let calls: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(index, (id, name, arguments))| {
            json!({ "index": index, "id": id, "function": { "name": name, "arguments": arguments } })
        })
        .collect();
    sse(&[delta(json!({ "tool_calls": calls })), usage(10, 5)])
}

/// A whole (not streamed) reply, as the classifier receives.
pub fn whole(text: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{ "message": { "content": text } }],
        "usage": { "prompt_tokens": 3, "completion_tokens": 1 },
    }))
}

pub struct Fixture {
    pub store: Arc<MemoryStore>,
    pub credentials: Arc<Credentials>,
    pub clock: Arc<FakeClock>,
    pub runner: Arc<Runner>,
    pub agent: Agent,
    pub events: Arc<Mutex<Vec<TurnEvent>>>,
}

impl Fixture {
    pub fn new() -> Self {
        let clock = Arc::new(FakeClock::default());
        Self {
            store: Arc::new(MemoryStore::new()),
            credentials: Arc::default(),
            agent: Agent::new(AgentId::new(), "Helper", "helper", clock.now()),
            clock,
            runner: Arc::default(),
            events: Arc::default(),
        }
    }

    pub fn choice(&self, base_url: &str) -> ModelChoice {
        let credential = self
            .credentials
            .add("ai", &[("base_url", base_url), ("api_key", AI_KEY)]);
        ModelChoice {
            credential_id: Some(credential),
            model: "test-model".into(),
        }
    }

    /// A fixture whose primary model is `server`.
    pub fn with_model(server: &MockServer) -> Self {
        let mut fixture = Self::new();
        fixture.agent.model.primary = Some(fixture.choice(&server.uri()));
        fixture
    }

    pub fn runtime(&self) -> AgentRuntime {
        AgentRuntime::new(
            self.store.clone(),
            self.credentials.clone(),
            reqwest::Client::new(),
            self.runner.clone(),
            self.clock.clone(),
        )
    }

    pub fn request(&self, input: &str) -> TurnRequest {
        TurnRequest {
            agent: self.agent.clone(),
            channel: "test".into(),
            session_key: "one".into(),
            external_user: None,
            input: input.into(),
            history: None,
            extra_instructions: None,
            cancel: CancellationToken::new(),
        }
    }

    /// Stores the agent, which usage records need.
    pub async fn save(&self) {
        if self.store.get_agent(self.agent.id).await.unwrap().is_none() {
            self.store.create_agent(self.agent.clone()).await.unwrap();
        }
    }

    pub async fn run_request(
        &self,
        runtime: AgentRuntime,
        request: TurnRequest,
    ) -> Result<TurnOutcome, TurnError> {
        self.save().await;
        let events = self.events.clone();
        let mut sink = move |event| events.lock().unwrap().push(event);
        tokio::time::timeout(
            Duration::from_secs(30),
            runtime.run_turn(request, &mut sink),
        )
        .await
        .expect("the turn hung")
    }

    pub async fn run(&self, input: &str) -> Result<TurnOutcome, TurnError> {
        self.run_request(self.runtime(), self.request(input)).await
    }

    pub fn streamed(&self) -> String {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                TurnEvent::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Every stored message of the first session.
    pub async fn stored(&self) -> Vec<AgentMessage> {
        let filter = SessionFilter {
            limit: 10,
            ..SessionFilter::default()
        };
        let page = self
            .store
            .list_agent_sessions(self.agent.id, &filter)
            .await
            .unwrap();
        self.store
            .list_agent_messages(self.agent.id, page.sessions[0].id, None)
            .await
            .unwrap()
    }

    pub async fn used(&self) -> AgentUsage {
        self.store
            .agent_usage(self.agent.id, self.clock.now().date_naive())
            .await
            .unwrap()
    }
}
