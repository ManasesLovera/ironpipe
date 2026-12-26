//! A test engine on a real SQLite store, with scriptable steps, a fake clock, and a
//! store wrapper that stops the world at any save point.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use chrono::{DateTime, NaiveDate, Utc};
use ironpipe_core::{
    Agent, AgentChannel, AgentChannelId, AgentChunk, AgentId, AgentKnowledgeFile, AgentMessage,
    AgentMessageId, AgentSession, AgentSessionId, AgentTool, AgentToolId, AgentUpdate, AgentUsage,
    ChildRun, Clock, CredentialId, CredentialResolver, Item, KnowledgeFileId, KnowledgeFileMeta,
    LogLevel, Node, NodeContext, NodeDescriptor, NodeGroup, NodeOutcome, NodeRegistry, NodeSpec,
    ParamField, ParamKind, PortMap, ResumeData, RunError, RunEvent, RunEventKind, RunHandle, RunId,
    RunLauncher, RunMode, RunRequest, RunResult, RunStatus, SaveRuns, SessionId, SuspendKind,
    SuspendRequest, TokenId, UsageBucket, VersionId, Workflow, WorkflowId, async_trait,
    store::{
        ActiveTrigger, AgentKnowledgeStore, AgentSessionStore, AgentStore, AgentUsageStore,
        ApiToken, AuthStore, ChatMessage, ChatStore, ChunkHit, ClaimKey, ClaimOutcome,
        CredentialMeta, CredentialStore, EncryptedBlob, NewRun, Owner, Publish, RunFilter, RunPage,
        RunRecord, RunState, RunStore, RunSummary, ScheduleStore, Session, SessionFilter,
        SessionPage, SettingsStore, StepRecord, Store, StoreError, StoredCredential, Suspension,
        SuspensionStore, TokenHash, TriggerFilter, VariableStore, WorkflowFilter, WorkflowPage,
        WorkflowRecord, WorkflowStore, WorkflowVersion,
    },
    testkit::{FakeClock, FakeScriptEngine, WorkflowBuilder},
};
use ironpipe_engine::{Engine, EngineConfig, EngineDeps};
use ironpipe_store::SqliteStore;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{sync::Semaphore, time::Instant};

/// What the steps did, seen from outside.
#[derive(Default)]
pub struct Probe {
    /// Node IDs whose attempts began, in order.
    pub starts: Mutex<Vec<String>>,
    /// Node IDs whose resume ran, in order.
    pub resumes: Mutex<Vec<String>>,
    gates: Mutex<std::collections::HashMap<String, Arc<Semaphore>>>,
}

impl Probe {
    /// How many times a node started or resumed.
    pub fn starts(&self, id: &str) -> usize {
        self.starts
            .lock()
            .unwrap()
            .iter()
            .filter(|node| *node == id)
            .count()
    }

    /// How many times the resume of a node ran.
    pub fn resumes(&self, id: &str) -> usize {
        self.resumes
            .lock()
            .unwrap()
            .iter()
            .filter(|node| *node == id)
            .count()
    }

    /// The gate a step waits on with the parameter `gate`.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Trigger,
    WorkflowTrigger,
    Set,
    Http,
    Wait,
    RunWorkflow,
}

pub struct TestNode {
    descriptor: NodeDescriptor,
    kind: Kind,
    probe: Arc<Probe>,
}

impl TestNode {
    pub fn new(kind: Kind, probe: Arc<Probe>) -> Self {
        let (node_type, group, inputs, safe, params): (
            &'static str,
            NodeGroup,
            Vec<&'static str>,
            bool,
            Vec<ParamField>,
        ) = match kind {
            Kind::Trigger => (
                "test.trigger",
                NodeGroup::Trigger,
                Vec::new(),
                true,
                Vec::new(),
            ),
            Kind::WorkflowTrigger => (
                "trigger.workflow_call",
                NodeGroup::Trigger,
                Vec::new(),
                true,
                Vec::new(),
            ),
            Kind::Set => ("test.set", NodeGroup::Logic, vec!["main"], true, Vec::new()),
            Kind::Http => (
                "test.http",
                NodeGroup::Action,
                vec!["main"],
                false,
                Vec::new(),
            ),
            Kind::Wait => (
                "test.wait",
                NodeGroup::Logic,
                vec!["main"],
                true,
                Vec::new(),
            ),
            Kind::RunWorkflow => (
                "test.run_workflow",
                NodeGroup::Action,
                vec!["main"],
                false,
                vec![ParamField::new("workflow", "Workflow", ParamKind::Workflow).expressions()],
            ),
        };
        Self {
            descriptor: NodeDescriptor {
                node_type,
                version: 1,
                name: node_type,
                description: "A scriptable test step.",
                group,
                icon: "box",
                inputs,
                params,
                safe_to_repeat: safe,
            },
            kind,
            probe,
        }
    }

    fn pass_through(
        &self,
        ctx: &dyn NodeContext,
        input: &PortMap,
        extra: serde_json::Map<String, Value>,
    ) -> Vec<Item> {
        let id = ctx.node().id.clone();
        let mut items = Vec::new();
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
        items
    }
}

fn kind_from_name(name: &str) -> SuspendKind {
    match name {
        "timer" => SuspendKind::Timer,
        "webhook" => SuspendKind::Webhook,
        "form" => SuspendKind::Form,
        "approval" => SuspendKind::Approval,
        "child" => SuspendKind::ChildRun,
        _ => SuspendKind::Approval,
    }
}

#[async_trait]
impl Node for TestNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec!["main".to_owned()]
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, ironpipe_core::NodeError> {
        let spec = ctx.node();
        let id = spec.id.clone();
        let p = match self.kind {
            Kind::Wait | Kind::RunWorkflow => ctx.params(0).await?,
            _ => spec.params.clone(),
        };
        self.probe.starts.lock().unwrap().push(id.clone());

        if let Some(ms) = p["sleep_ms"].as_u64() {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        if let Some(gate) = p["gate"].as_str() {
            self.probe.gate(gate).acquire().await.unwrap().forget();
        }
        if let Some(fail) = p.get("fail") {
            let mut error = ironpipe_core::NodeError::new("boom", "The step failed on purpose.");
            if fail["retryable"] == json!(true) {
                error = error.retryable();
            }
            return Err(error);
        }

        match self.kind {
            Kind::Trigger | Kind::WorkflowTrigger => {
                let items: Vec<Item> = input.values().flatten().cloned().collect();
                let mut extra = serde_json::Map::new();
                extra.insert("workflow_name".into(), json!(ctx.run().workflow_name));
                let items = if items.is_empty() {
                    let mut json = serde_json::Map::new();
                    json.insert("trail".into(), json!([id]));
                    json.insert("workflow_name".into(), json!(ctx.run().workflow_name));
                    vec![Item::new(json)]
                } else {
                    items
                        .into_iter()
                        .map(|item| {
                            let mut json = item.json.clone();
                            let mut trail = json
                                .get("trail")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default();
                            trail.push(json!(id));
                            json.insert("trail".into(), Value::Array(trail));
                            json.extend(extra.clone());
                            Item::new(json)
                        })
                        .collect()
                };
                Ok(NodeOutcome::Output(PortMap::from([(
                    "main".to_owned(),
                    items,
                )])))
            }
            Kind::Set | Kind::Http => {
                let mut extra = serde_json::Map::new();
                if let Some(set) = p.get("set").and_then(Value::as_object) {
                    extra.extend(set.clone());
                }
                let items = self.pass_through(ctx, &input, extra);
                Ok(NodeOutcome::Output(PortMap::from([(
                    "main".to_owned(),
                    items,
                )])))
            }
            Kind::Wait => {
                if p["resume_url"] == json!(true) {
                    let url = ctx.resume_url().await?;
                    ctx.log(LogLevel::Info, &format!("resume link {url}"));
                }
                let kind = kind_from_name(p["kind"].as_str().unwrap_or("approval"));
                let wake_at = p["wake_at_ms"]
                    .as_i64()
                    .and_then(DateTime::from_timestamp_millis);
                Ok(NodeOutcome::Suspend(SuspendRequest {
                    kind,
                    wake_at,
                    page: json!({ "title": "Waiting", "node": id }),
                }))
            }
            Kind::RunWorkflow => {
                let target: WorkflowId = p["workflow"].as_str().unwrap().parse().unwrap();
                let wait = p["wait"].as_bool().unwrap_or(true);
                let items: Vec<Item> = input.values().flatten().cloned().collect();
                match ctx.run_workflow(target, items, wait).await? {
                    ChildRun::Waiting(child) => Ok(NodeOutcome::Suspend(SuspendRequest {
                        kind: SuspendKind::ChildRun,
                        wake_at: None,
                        page: json!({ "child": child.to_string() }),
                    })),
                    ChildRun::Started(child) => {
                        let extra = serde_json::Map::from_iter([(
                            "child_started".to_owned(),
                            json!(child.to_string()),
                        )]);
                        let items = self.pass_through(ctx, &input, extra);
                        Ok(NodeOutcome::Output(PortMap::from([(
                            "main".to_owned(),
                            items,
                        )])))
                    }
                    ChildRun::Finished(items) => Ok(NodeOutcome::Output(PortMap::from([(
                        "main".to_owned(),
                        items,
                    )]))),
                }
            }
        }
    }

    async fn resume(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
        data: ResumeData,
    ) -> Result<NodeOutcome, ironpipe_core::NodeError> {
        let spec = ctx.node();
        let id = spec.id.clone();
        let p = match self.kind {
            Kind::Wait | Kind::RunWorkflow => ctx.params(0).await?,
            _ => spec.params.clone(),
        };
        self.probe.resumes.lock().unwrap().push(id.clone());
        match self.kind {
            Kind::Wait => {
                if let Some(times) = p["resume_again_times"].as_u64() {
                    let resumed = self.probe.resumes(&id) as u64;
                    if resumed <= times {
                        let kind = kind_from_name(p["kind"].as_str().unwrap_or("approval"));
                        return Ok(NodeOutcome::Suspend(SuspendRequest {
                            kind,
                            wake_at: p["wake_at_ms"]
                                .as_i64()
                                .and_then(DateTime::from_timestamp_millis),
                            page: json!({ "title": "Waiting again", "node": id }),
                        }));
                    }
                }
                let extra = match data {
                    ResumeData::Timer => {
                        serde_json::Map::from_iter([("resumed".to_owned(), json!("timer"))])
                    }
                    ResumeData::TimedOut => {
                        serde_json::Map::from_iter([("resumed".to_owned(), json!("timeout"))])
                    }
                    ResumeData::Submitted(value) => serde_json::Map::from_iter([
                        ("resumed".to_owned(), json!("submitted")),
                        ("submitted".to_owned(), value),
                    ]),
                    ResumeData::ChildFinished(value) => serde_json::Map::from_iter([
                        ("resumed".to_owned(), json!("child")),
                        ("child".to_owned(), value),
                    ]),
                };
                let items = self.pass_through(ctx, &input, extra);
                Ok(NodeOutcome::Output(PortMap::from([(
                    "main".to_owned(),
                    items,
                )])))
            }
            Kind::RunWorkflow => {
                let ResumeData::ChildFinished(value) = data else {
                    return Err(ironpipe_core::NodeError::new(
                        "unexpected_resume",
                        "Expected a child result.",
                    ));
                };
                let child = &value["children"][0];
                let status = child["status"].as_str().unwrap_or("failed");
                if status == "success" {
                    let items: Vec<Item> = child["output"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|v| v.as_object().cloned().map(Item::new))
                        .collect();
                    let items = if items.is_empty() {
                        self.pass_through(
                            ctx,
                            &input,
                            serde_json::Map::from_iter([("child_done".to_owned(), json!(true))]),
                        )
                    } else {
                        items
                    };
                    return Ok(NodeOutcome::Output(PortMap::from([(
                        "main".to_owned(),
                        items,
                    )])));
                }
                let error = &child["error"];
                let code = error["code"].as_str().unwrap_or("child_failed").to_owned();
                let message = error["message"]
                    .as_str()
                    .unwrap_or("The called workflow failed.")
                    .to_owned();
                if p["catch"] == json!(true) {
                    let extra = serde_json::Map::from_iter([
                        ("child_error".to_owned(), json!(code)),
                        ("child_status".to_owned(), json!(status)),
                    ]);
                    let items = self.pass_through(ctx, &input, extra);
                    return Ok(NodeOutcome::Output(PortMap::from([(
                        "main".to_owned(),
                        items,
                    )])));
                }
                let mut node_error = ironpipe_core::NodeError::new(code.clone(), message.clone());
                if status == "cancelled" {
                    node_error = ironpipe_core::NodeError::new(
                        "child_cancelled",
                        "The called workflow was cancelled.",
                    );
                }
                Err(node_error.with_details(json!({
                    "child_run": child["run_id"],
                    "child_error": code,
                })))
            }
            _ => Err(ironpipe_core::NodeError::new(
                "not_resumable",
                "This test step cannot resume.",
            )),
        }
    }
}

/// A store that allows a fixed number of successful writes and then refuses every
/// call, like a process that died right after that write.
pub struct CrashStore {
    pub inner: Arc<SqliteStore>,
    pub limit: usize,
    pub writes: AtomicUsize,
    /// Wait before creating a suspension of this run until a child run exists and has
    /// ended. Reproduces a child that finishes before its parent saves its wait.
    pub delay_suspension_for_run: Mutex<Option<RunId>>,
    /// Wait before saving a step of this node. Reproduces a slow save while the run is
    /// settling.
    pub delay_save_step: Mutex<Option<(String, Duration)>>,
}

impl CrashStore {
    fn gate(&self) -> Result<(), StoreError> {
        if self.writes.load(Ordering::SeqCst) >= self.limit {
            Err(StoreError::Backend("simulated crash".into()))
        } else {
            Ok(())
        }
    }

    pub fn delay_suspension_for(&self, run: RunId) {
        *self.delay_suspension_for_run.lock().unwrap() = Some(run);
    }

    pub fn delay_save_of(&self, node: &str, wait: Duration) {
        *self.delay_save_step.lock().unwrap() = Some((node.to_owned(), wait));
    }

    async fn before_create_suspension(&self, suspension: &Suspension) {
        let Some(run) = *self.delay_suspension_for_run.lock().unwrap() else {
            return;
        };
        if suspension.run_id != run {
            return;
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let children = self
                .inner
                .list_runs(&RunFilter {
                    parent_run_id: Some(run),
                    limit: 100,
                    ..RunFilter::default()
                })
                .await
                .map(|page| page.runs)
                .unwrap_or_default();
            if !children.is_empty() && children.iter().all(|child| child.status.is_terminal()) {
                break;
            }
            if std::time::Instant::now() > deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        // Let the child finish trying to wake its parent before the wait exists.
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    async fn before_save_step(&self, step: &StepRecord) {
        let wait_for = self.delay_save_step.lock().unwrap().clone();
        if let Some((node, wait)) = wait_for
            && step.node_id == node
        {
            tokio::time::sleep(wait).await;
        }
    }
}

impl std::fmt::Debug for CrashStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CrashStore").finish_non_exhaustive()
    }
}

include!("crash_store_impl.rs");

/// A test environment: one SQLite database, a fake clock, and the probe.
pub struct Fixture {
    pub dir: TempDir,
    pub store: Arc<SqliteStore>,
    pub clock: Arc<FakeClock>,
    pub probe: Arc<Probe>,
    pub registry: Arc<NodeRegistry>,
}

impl Fixture {
    pub async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(
            SqliteStore::open(dir.path().join("test.sqlite"))
                .await
                .unwrap(),
        );
        let clock = Arc::new(FakeClock::default());
        let probe = Arc::new(Probe::default());
        let mut registry = NodeRegistry::new();
        for kind in [
            Kind::Trigger,
            Kind::WorkflowTrigger,
            Kind::Set,
            Kind::Http,
            Kind::Wait,
            Kind::RunWorkflow,
        ] {
            registry.register(TestNode::new(kind, Arc::clone(&probe)));
        }
        Self {
            dir,
            store,
            clock,
            probe,
            registry: Arc::new(registry),
        }
    }

    pub fn engine(&self) -> Engine {
        self.engine_with_store(self.store.clone(), EngineConfig::default())
    }

    pub fn engine_with_config(&self, config: EngineConfig) -> Engine {
        self.engine_with_store(self.store.clone(), config)
    }

    pub fn engine_with_store(&self, store: Arc<dyn Store>, config: EngineConfig) -> Engine {
        struct NoCredentials;
        #[async_trait]
        impl CredentialResolver for NoCredentials {
            async fn get(
                &self,
                id: &str,
            ) -> Result<ironpipe_core::Credential, ironpipe_core::CredentialError> {
                Err(ironpipe_core::CredentialError::NotFound(id.to_owned()))
            }
        }
        Engine::new(
            EngineDeps {
                clock: self.clock.clone(),
                store,
                script: Arc::new(FakeScriptEngine::new()),
                registry: Arc::clone(&self.registry),
                credentials: Arc::new(NoCredentials),
                http: reqwest::Client::new(),
            },
            config,
        )
    }

    pub async fn create_workflow(&self, workflow: &Workflow) -> WorkflowId {
        let id = WorkflowId::new();
        self.store
            .create_workflow(id, workflow.clone(), self.clock.now())
            .await
            .unwrap();
        id
    }

    /// Creates a workflow and publishes its current draft.
    pub async fn publish(&self, workflow: &Workflow) -> (WorkflowId, VersionId) {
        let id = self.create_workflow(workflow).await;
        let record = self.store.get_workflow(id).await.unwrap().unwrap();
        let version_id = VersionId::new();
        self.store
            .publish(Publish {
                workflow_id: id,
                expected_revision: record.revision,
                version_id,
                name: "v1".into(),
                description: String::new(),
                triggers: Vec::new(),
                now: self.clock.now(),
            })
            .await
            .unwrap();
        (id, version_id)
    }

    pub fn request(
        &self,
        workflow_id: WorkflowId,
        workflow: &Workflow,
        trigger: &str,
    ) -> RunRequest {
        RunRequest {
            run_id: RunId::new(),
            workflow_id,
            version_id: None,
            definition: workflow.clone(),
            trigger_node: trigger.to_owned(),
            mode: RunMode::Manual,
            input: vec![Item::new(json!({ "n": 1 }).as_object().unwrap().clone())],
            target_node: None,
            reuse: std::collections::BTreeMap::new(),
            parent: None,
            dedupe_key: None,
        }
    }

    pub async fn start(&self, engine: &Engine, workflow: &Workflow) -> RunHandle {
        let id = self.create_workflow(workflow).await;
        engine.start(self.request(id, workflow, "t")).await.unwrap()
    }

    pub async fn run(&self, engine: &Engine, workflow: &Workflow) -> (RunId, RunResult) {
        let handle = self.start(engine, workflow).await;
        let run_id = handle.run_id;
        let result = handle.result.await.unwrap();
        (run_id, result)
    }

    pub async fn state(&self, run: RunId) -> RunState {
        self.store
            .load_run(run)
            .await
            .unwrap()
            .expect("the run is stored")
    }

    pub async fn status(&self, run: RunId) -> Option<RunStatus> {
        self.store
            .load_run(run)
            .await
            .unwrap()
            .map(|state| state.run.status)
    }

    pub async fn suspensions(&self, run: RunId) -> Vec<Suspension> {
        self.store.list_suspensions(run).await.unwrap()
    }

    /// Waits until a run reaches `status`, or panics after a short while.
    pub async fn wait_status(&self, run: RunId, status: RunStatus) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if self.status(run).await == Some(status) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the run never reached {status:?}; it is {:?}",
                self.status(run).await
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
}

pub fn trigger(id: &str) -> NodeSpec {
    NodeSpec::new(id, "test.trigger")
}

pub fn workflow_trigger(id: &str) -> NodeSpec {
    NodeSpec::new(id, "trigger.workflow_call")
}

pub fn set(id: &str) -> NodeSpec {
    NodeSpec::new(id, "test.set")
}

pub fn http(id: &str) -> NodeSpec {
    NodeSpec::new(id, "test.http")
}

pub fn wait(id: &str) -> NodeSpec {
    NodeSpec::new(id, "test.wait")
}

pub fn run_workflow(id: &str, target: WorkflowId, wait_for_it: bool) -> NodeSpec {
    NodeSpec::new(id, "test.run_workflow").with_params(json!({
        "workflow": target.to_string(),
        "wait": wait_for_it,
    }))
}

/// A simple linear workflow builder.
pub struct Linear {
    builder: WorkflowBuilder,
    last: String,
}

impl Linear {
    pub fn new(name: &str, trigger_spec: NodeSpec) -> Self {
        let last = trigger_spec.id.clone();
        let builder = WorkflowBuilder::new(name).spec(trigger_spec);
        Self { builder, last }
    }

    pub fn then(mut self, spec: NodeSpec) -> Self {
        let id = spec.id.clone();
        self.builder = self.builder.spec(spec).edge(&self.last, &id);
        self.last = id;
        self
    }

    pub fn branch(mut self, spec: NodeSpec) -> Self {
        let id = spec.id.clone();
        self.builder = self.builder.spec(spec).edge(&self.last, &id);
        self
    }

    pub fn build(self) -> Workflow {
        self.builder.build()
    }
}

/// The trail of the first output item.
pub fn trail(result: &RunResult) -> Vec<String> {
    result.output[0]
        .json
        .get("trail")
        .and_then(Value::as_array)
        .map(|trail| {
            trail
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn step_status(state: &RunState, id: &str) -> Option<ironpipe_core::StepStatus> {
    state
        .steps
        .iter()
        .find(|step| step.node_id == id)
        .map(|step| step.status)
}

pub fn save_all() -> SaveRuns {
    SaveRuns::All
}

/// Extracts the resume token from the log line the wait step wrote.
pub fn resume_token(state: &RunState, node_id: &str) -> Option<String> {
    let step = state.steps.iter().find(|step| step.node_id == node_id)?;
    step.logs.iter().find_map(|entry| {
        entry
            .message
            .strip_prefix("resume link ")
            .and_then(|url| url.rsplit('/').next())
            .map(str::to_owned)
    })
}

/// Waits for an event of a run that matches, collecting events in the meantime.
pub fn drain_events(mut receiver: tokio::sync::broadcast::Receiver<RunEvent>) -> Vec<RunEventKind> {
    let mut kinds = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        kinds.push(event.kind);
    }
    kinds
}

/// The child runs of a run.
pub async fn children(fixture: &Fixture, parent: RunId) -> Vec<RunSummary> {
    fixture
        .store
        .list_runs(&RunFilter {
            parent_run_id: Some(parent),
            limit: 100,
            ..RunFilter::default()
        })
        .await
        .unwrap()
        .runs
}

/// The first `main` output map of a result's items.
pub fn outputs(result: &RunResult) -> Vec<Value> {
    result
        .output
        .iter()
        .map(|item| Value::Object(item.json.clone()))
        .collect()
}
