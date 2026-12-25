//! A test engine with scriptable steps.
//!
//! The step type `test.step` (and the trigger `test.trigger`) reads its behavior from
//! its parameters, so a test describes a whole workflow as data:
//!
//! - `outputs`: output names, default `["main"]`.
//! - `emit`: outputs that get items, default the first output.
//! - `fail`: `{ "times": n, "retryable": bool, "retry_after_ms": ms }` fails the first
//!   `n` attempts, or every attempt without `times`.
//! - `sleep_ms`: waits before finishing. `gate`: waits for a permit of a named gate.
//! - `panic`: panics. `script`: runs a script and puts its value in `value`.
//! - `leak`: reads the credential with this ID and writes its `token` everywhere.
//! - `leak_error`: with `leak`, fails with the token in the error.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use ironpipe_core::{
    Credential, CredentialError, CredentialId, CredentialResolver, Item, LogLevel, Node,
    NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry, NodeSpec,
    PortMap, RunEvent, RunEventKind, RunHandle, RunId, RunLauncher, RunMode, RunRequest, RunResult,
    Secret, Workflow, WorkflowId, async_trait,
    store::{RunState, RunStore, WorkflowStore},
    testkit::{FakeClock, FakeScriptEngine, MemoryStore},
};
use ironpipe_engine::{Engine, EngineConfig, EngineDeps};
use serde_json::{Value, json};
use tokio::{sync::Semaphore, task::JoinHandle};

/// What the steps did, seen from outside.
#[derive(Default)]
pub struct Probe {
    /// Node IDs in the order their attempts began.
    pub starts: Mutex<Vec<String>>,
    attempts: Mutex<HashMap<String, u32>>,
    running: AtomicUsize,
    pub max_running: AtomicUsize,
    gates: Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl Probe {
    /// Number of attempts that began for a node.
    pub fn attempts(&self, id: &str) -> u32 {
        self.attempts.lock().unwrap().get(id).copied().unwrap_or(0)
    }

    /// How many times a node was started.
    pub fn started(&self, id: &str) -> usize {
        self.starts
            .lock()
            .unwrap()
            .iter()
            .filter(|s| *s == id)
            .count()
    }

    pub fn gate(&self, name: &str) -> Arc<Semaphore> {
        Arc::clone(
            self.gates
                .lock()
                .unwrap()
                .entry(name.to_owned())
                .or_insert_with(|| Arc::new(Semaphore::new(0))),
        )
    }
}

struct Running<'a>(&'a Probe);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct TestNode {
    descriptor: NodeDescriptor,
    probe: Arc<Probe>,
}

impl TestNode {
    fn new(node_type: &'static str, group: NodeGroup, probe: Arc<Probe>) -> Self {
        Self {
            descriptor: NodeDescriptor {
                node_type,
                version: 1,
                name: node_type,
                description: "A scriptable test step.",
                group,
                icon: "box",
                inputs: if group == NodeGroup::Trigger {
                    Vec::new()
                } else {
                    vec!["main", "other"]
                },
                params: Vec::new(),
                safe_to_repeat: true,
            },
            probe,
        }
    }
}

fn strings(value: &Value) -> Option<Vec<String>> {
    Some(
        value
            .as_array()?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
    )
}

#[async_trait]
impl Node for TestNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn outputs(&self, params: &Value) -> Vec<String> {
        strings(&params["outputs"]).unwrap_or_else(|| vec!["main".to_owned()])
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let spec = ctx.node();
        let (id, p) = (spec.id.clone(), &spec.params);
        let attempt = {
            let mut attempts = self.probe.attempts.lock().unwrap();
            let n = attempts.entry(id.clone()).or_default();
            *n += 1;
            *n
        };
        self.probe.starts.lock().unwrap().push(id.clone());
        let now = self.probe.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.probe.max_running.fetch_max(now, Ordering::SeqCst);
        let _running = Running(&self.probe);

        assert!(p["panic"] != json!(true), "test panic");
        if let Some(ms) = p["sleep_ms"].as_u64() {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        }
        if let Some(gate) = p["gate"].as_str() {
            self.probe.gate(gate).acquire().await.unwrap().forget();
        }
        if let Some(fail) = p.get("fail") {
            let times = fail["times"].as_u64().unwrap_or(u64::MAX);
            if u64::from(attempt) <= times {
                let mut error = NodeError::new("boom", "The step failed on purpose.");
                if fail["retryable"] == json!(true) {
                    error = error.retryable();
                }
                if let Some(ms) = fail["retry_after_ms"].as_u64() {
                    error = error.with_retry_after(std::time::Duration::from_millis(ms));
                }
                return Err(error);
            }
        }

        let mut extra = serde_json::Map::new();
        if let Some(credential) = p["leak"].as_str() {
            let credential = ctx.credential(credential).await?;
            let token = credential.field("token").unwrap().to_owned();
            ctx.log(LogLevel::Info, &format!("calling with {token}"));
            let (a, b) = token.split_at(5);
            ctx.stream_text(&format!("start {a}"));
            ctx.stream_text(&format!("{b} end"));
            extra.insert("echo".into(), json!(format!("Bearer {token}!")));
            if p["leak_error"] == json!(true) {
                return Err(NodeError::new("leaky", format!("rejected {token}"))
                    .with_details(json!({ "auth": format!("Bearer {token}") })));
            }
        }
        if let Some(source) = p["script"].as_str() {
            extra.insert("value".into(), ctx.run_script(source, None).await?);
        }

        let mut items: Vec<Item> = Vec::new();
        for item in input.values().flatten() {
            let mut json = item.json.clone();
            let mut trail = json
                .get("trail")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            trail.push(json!(id));
            json.insert("trail".into(), Value::Array(trail));
            json.extend(extra.clone());
            items.push(Item::new(json));
        }
        if items.is_empty() {
            let mut json = serde_json::Map::new();
            json.insert("trail".into(), json!([id]));
            json.extend(extra);
            items.push(Item::new(json));
        }
        let outputs = self.outputs(p);
        let emit = strings(&p["emit"]).unwrap_or_else(|| outputs.iter().take(1).cloned().collect());
        Ok(NodeOutcome::Output(
            emit.into_iter().map(|port| (port, items.clone())).collect(),
        ))
    }
}

/// Credentials by ID.
#[derive(Default)]
pub struct TestCredentials(Mutex<HashMap<String, Credential>>);

impl TestCredentials {
    pub fn add(&self, id: &str, token: &str) {
        let credential = Credential {
            id: CredentialId::new(),
            name: id.to_owned(),
            credential_type: "bearer".to_owned(),
            fields: BTreeMap::from([("token".to_owned(), Secret::new(token))]),
        };
        self.0.lock().unwrap().insert(id.to_owned(), credential);
    }
}

#[async_trait]
impl CredentialResolver for TestCredentials {
    async fn get(&self, id: &str) -> Result<Credential, CredentialError> {
        self.0
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| CredentialError::NotFound(id.to_owned()))
    }
}

pub struct Harness {
    pub engine: Engine,
    pub store: Arc<MemoryStore>,
    pub clock: Arc<FakeClock>,
    pub probe: Arc<Probe>,
    pub credentials: Arc<TestCredentials>,
}

pub fn trigger(id: &str) -> NodeSpec {
    NodeSpec::new(id, "test.trigger")
}

pub fn step(id: &str) -> NodeSpec {
    NodeSpec::new(id, "test.step")
}

pub fn item(value: Value) -> Item {
    Item::new(value.as_object().unwrap().clone())
}

impl Harness {
    pub fn new() -> Self {
        Self::with(EngineConfig::default(), FakeScriptEngine::new())
    }

    pub fn with(config: EngineConfig, script: FakeScriptEngine) -> Self {
        let probe = Arc::new(Probe::default());
        let mut registry = NodeRegistry::new();
        registry.register(TestNode::new(
            "test.trigger",
            NodeGroup::Trigger,
            Arc::clone(&probe),
        ));
        registry.register(TestNode::new(
            "test.step",
            NodeGroup::Logic,
            Arc::clone(&probe),
        ));
        let store = Arc::new(MemoryStore::new());
        let clock = Arc::new(FakeClock::default());
        let credentials = Arc::new(TestCredentials::default());
        let engine = Engine::new(
            EngineDeps {
                clock: clock.clone(),
                store: store.clone(),
                script: Arc::new(script),
                registry: Arc::new(registry),
                credentials: credentials.clone(),
                http: reqwest::Client::new(),
            },
            config,
        );
        Self {
            engine,
            store,
            clock,
            probe,
            credentials,
        }
    }

    /// A request for a manual run from `trigger`, after storing the workflow.
    pub async fn request(&self, workflow: &Workflow, trigger: &str) -> RunRequest {
        let workflow_id = WorkflowId::new();
        self.store
            .create_workflow(
                workflow_id,
                workflow.clone(),
                ironpipe_core::Clock::now(&*self.clock),
            )
            .await
            .unwrap();
        RunRequest {
            run_id: RunId::new(),
            workflow_id,
            version_id: None,
            definition: workflow.clone(),
            trigger_node: trigger.to_owned(),
            mode: RunMode::Manual,
            input: vec![item(json!({ "n": 1 }))],
            target_node: None,
            reuse: BTreeMap::new(),
            parent: None,
            dedupe_key: None,
        }
    }

    pub async fn start(&self, workflow: &Workflow) -> RunHandle {
        let request = self.request(workflow, "t").await;
        self.engine.start(request).await.unwrap()
    }

    /// Runs the workflow from the trigger `t` and waits for the result.
    pub async fn run(&self, workflow: &Workflow) -> (RunId, RunResult) {
        let handle = self.start(workflow).await;
        let id = handle.run_id;
        (id, handle.result.await.unwrap())
    }

    pub async fn state(&self, run: RunId) -> RunState {
        self.store
            .load_run(run)
            .await
            .unwrap()
            .expect("the run is stored")
    }

    /// Collects every event of the run, checking against the store as they arrive that
    /// the state an event describes is already saved.
    pub fn watch(&self, run: RunId) -> JoinHandle<Vec<RunEvent>> {
        let mut receiver = self.engine.subscribe(run);
        let store = Arc::clone(&self.store);
        tokio::spawn(async move {
            let mut events = Vec::new();
            loop {
                let event = match receiver.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                let state = store.load_run(run).await.unwrap();
                match &event.kind {
                    RunEventKind::StepStarted {
                        node_id, attempt, ..
                    } => {
                        let step = state
                            .unwrap()
                            .steps
                            .into_iter()
                            .find(|s| &s.node_id == node_id);
                        assert!(
                            step.unwrap().attempts >= *attempt,
                            "step_started before save"
                        );
                    }
                    RunEventKind::StepFinished(summary) => {
                        let step = state
                            .unwrap()
                            .steps
                            .into_iter()
                            .find(|s| s.node_id == summary.node_id)
                            .expect("step_finished before the step was saved");
                        assert_eq!(step.status, summary.status, "step_finished before save");
                        assert_eq!(step.seq, summary.seq);
                    }
                    RunEventKind::RunStarted => {
                        assert_eq!(
                            state.unwrap().run.status,
                            ironpipe_core::RunStatus::Running,
                            "run_started before save"
                        );
                    }
                    RunEventKind::RunFinished { status, .. } => {
                        if let Some(state) = state {
                            assert_eq!(state.run.status, *status, "run_finished before save");
                        }
                    }
                    _ => {}
                }
                events.push(event);
            }
            events
        })
    }
}

impl Default for Harness {
    fn default() -> Self {
        Self::new()
    }
}

/// The status of a step in a stored run.
pub fn status(state: &RunState, id: &str) -> Option<ironpipe_core::StepStatus> {
    state
        .steps
        .iter()
        .find(|s| s.node_id == id)
        .map(|s| s.status)
}

/// The first item of a result.
pub fn first(result: &RunResult) -> Value {
    Value::Object(result.output[0].json.clone())
}
