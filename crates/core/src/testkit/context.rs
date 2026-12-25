use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use async_trait::async_trait;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{FakeClock, FakeScriptEngine, MemoryStore};
use crate::{
    ChildRun, Clock, Credential, CredentialError, Item, JsonMap, LogEntry, LogLevel, NodeContext,
    NodeDescriptor, NodeError, NodeSpec, RunId, RunInfo, RunMode, Scope, ScopeRun, ScopeWorkflow,
    ScriptEngine, StepData, TriggerResponse, WorkflowId, resolve_params, store::ChatStore,
};

/// A recorded [`NodeContext::run_workflow`] call.
#[derive(Debug, Clone, PartialEq)]
pub struct ChildCall {
    /// The target.
    pub workflow_id: WorkflowId,
    /// Items passed.
    pub items: Vec<Item>,
    /// Whether the caller waits.
    pub wait: bool,
}

#[derive(Debug, Default)]
struct Recorded {
    responses: Vec<TriggerResponse>,
    logs: Vec<LogEntry>,
    streamed: Vec<String>,
    child_calls: Vec<ChildCall>,
    child_results: VecDeque<ChildRun>,
}

/// Builds a [`FakeContext`].
pub struct FakeContextBuilder {
    node: NodeSpec,
    descriptor: Option<NodeDescriptor>,
    items: Vec<Item>,
    engine: Arc<dyn ScriptEngine>,
    credentials: Vec<Credential>,
    vars: JsonMap,
    steps: BTreeMap<String, StepData>,
    chat: Arc<MemoryStore>,
    clock: Arc<FakeClock>,
    mode: RunMode,
    child_results: VecDeque<ChildRun>,
}

impl FakeContextBuilder {
    /// Sets the step's descriptor, so only its `expressions` fields are resolved and
    /// defaults apply. Without it every string is resolved.
    #[must_use]
    pub fn descriptor(mut self, descriptor: &NodeDescriptor) -> Self {
        self.descriptor = Some(descriptor.clone());
        self
    }

    /// The input items that parameters and scripts see.
    #[must_use]
    pub fn items(mut self, items: Vec<Item>) -> Self {
        self.items = items;
        self
    }

    /// Replaces the [`FakeScriptEngine`].
    #[must_use]
    pub fn script_engine(mut self, engine: impl ScriptEngine + 'static) -> Self {
        self.engine = Arc::new(engine);
        self
    }

    /// Adds a credential.
    #[must_use]
    pub fn credential(mut self, credential: Credential) -> Self {
        self.credentials.push(credential);
        self
    }

    /// Adds a variable.
    #[must_use]
    pub fn var(mut self, key: &str, value: Value) -> Self {
        self.vars.insert(key.into(), value);
        self
    }

    /// Adds the output of a finished step.
    #[must_use]
    pub fn step(mut self, id: &str, items: Vec<Item>) -> Self {
        self.steps.insert(
            id.into(),
            StepData {
                items: items.into(),
            },
        );
        self
    }

    /// Shares a chat store.
    #[must_use]
    pub fn chat_store(mut self, store: Arc<MemoryStore>) -> Self {
        self.chat = store;
        self
    }

    /// Shares a clock.
    #[must_use]
    pub fn clock(mut self, clock: Arc<FakeClock>) -> Self {
        self.clock = clock;
        self
    }

    /// Sets the run mode; manual by default.
    #[must_use]
    pub fn mode(mut self, mode: RunMode) -> Self {
        self.mode = mode;
        self
    }

    /// Queues the result of the next child run.
    #[must_use]
    pub fn child_result(mut self, result: ChildRun) -> Self {
        self.child_results.push_back(result);
        self
    }

    /// The context.
    #[must_use]
    pub fn build(self) -> FakeContext {
        let run = RunInfo {
            run_id: RunId::new(),
            workflow_id: WorkflowId::new(),
            workflow_name: "Test".into(),
            mode: self.mode,
            trigger_node: "trigger".into(),
            started_at: self.clock.now(),
            parent_run_id: None,
            depth: 0,
        };
        FakeContext {
            run,
            node: self.node,
            descriptor: self.descriptor,
            items: self.items.into(),
            engine: self.engine,
            credentials: self.credentials,
            vars: Arc::new(self.vars),
            steps: Arc::new(self.steps),
            chat: self.chat,
            clock: self.clock,
            http: reqwest::Client::new(),
            cancel: CancellationToken::new(),
            recorded: Mutex::new(Recorded {
                child_results: self.child_results,
                ..Recorded::default()
            }),
        }
    }
}

/// A [`NodeContext`] for testing one step. It records what the step does.
pub struct FakeContext {
    run: RunInfo,
    node: NodeSpec,
    descriptor: Option<NodeDescriptor>,
    items: Arc<[Item]>,
    engine: Arc<dyn ScriptEngine>,
    credentials: Vec<Credential>,
    vars: Arc<JsonMap>,
    steps: Arc<BTreeMap<String, StepData>>,
    chat: Arc<MemoryStore>,
    clock: Arc<FakeClock>,
    http: reqwest::Client,
    cancel: CancellationToken,
    recorded: Mutex<Recorded>,
}

impl FakeContext {
    /// Starts building a context for a step.
    #[must_use]
    pub fn builder(node: NodeSpec) -> FakeContextBuilder {
        FakeContextBuilder {
            node,
            descriptor: None,
            items: Vec::new(),
            engine: Arc::new(FakeScriptEngine::new()),
            credentials: Vec::new(),
            vars: JsonMap::new(),
            steps: BTreeMap::new(),
            chat: Arc::default(),
            clock: Arc::default(),
            mode: RunMode::Manual,
            child_results: VecDeque::new(),
        }
    }

    /// Every response sent. The engine would use only the first.
    #[must_use]
    pub fn responses(&self) -> Vec<TriggerResponse> {
        self.recorded().responses.clone()
    }

    /// Lines logged by the step and its scripts.
    #[must_use]
    pub fn logs(&self) -> Vec<LogEntry> {
        self.recorded().logs.clone()
    }

    /// Streamed text, one entry per call.
    #[must_use]
    pub fn streamed(&self) -> Vec<String> {
        self.recorded().streamed.clone()
    }

    /// Child runs requested.
    #[must_use]
    pub fn child_calls(&self) -> Vec<ChildCall> {
        self.recorded().child_calls.clone()
    }

    fn recorded(&self) -> MutexGuard<'_, Recorded> {
        self.recorded.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn scope(&self, index: usize) -> Scope {
        let now = self.clock.now().fixed_offset();
        Scope {
            items: Arc::clone(&self.items),
            index,
            steps: Arc::clone(&self.steps),
            run: ScopeRun {
                id: self.run.run_id,
                mode: self.run.mode,
                started_at: self.run.started_at.fixed_offset(),
            },
            workflow: ScopeWorkflow {
                id: self.run.workflow_id,
                name: self.run.workflow_name.clone(),
            },
            vars: Arc::clone(&self.vars),
            now,
            cancel: self.cancel.clone(),
        }
    }
}

#[async_trait]
impl NodeContext for FakeContext {
    fn run(&self) -> &RunInfo {
        &self.run
    }

    fn node(&self) -> &NodeSpec {
        &self.node
    }

    async fn params(&self, item_index: usize) -> Result<Value, NodeError> {
        let scope = self.scope(item_index);
        let resolved = match &self.descriptor {
            Some(descriptor) => {
                resolve_params(&*self.engine, descriptor, &self.node.params, &scope).await
            }
            None => self.engine.resolve(&self.node.params, &scope).await,
        };
        Ok(resolved?)
    }

    async fn credential(&self, id: &str) -> Result<Credential, NodeError> {
        self.credentials
            .iter()
            .find(|c| c.id.to_string() == id)
            .cloned()
            .ok_or_else(|| CredentialError::NotFound(id.into()).into())
    }

    async fn run_script(
        &self,
        source: &str,
        item_index: Option<usize>,
    ) -> Result<Value, NodeError> {
        let scope = self.scope(item_index.unwrap_or(0));
        match self.engine.run(source, &scope).await {
            Ok(output) => {
                self.recorded().logs.extend(output.logs);
                Ok(output.value)
            }
            Err(mut error) => {
                self.recorded().logs.append(&mut error.logs);
                Err(error.into())
            }
        }
    }

    async fn run_workflow(
        &self,
        id: WorkflowId,
        items: Vec<Item>,
        wait: bool,
    ) -> Result<ChildRun, NodeError> {
        let mut recorded = self.recorded();
        recorded.child_calls.push(ChildCall {
            workflow_id: id,
            items,
            wait,
        });
        recorded
            .child_results
            .pop_front()
            .ok_or_else(|| NodeError::new("workflow_not_found", "No child run result was queued."))
    }

    async fn respond(&self, response: TriggerResponse) -> Result<(), NodeError> {
        self.recorded().responses.push(response);
        Ok(())
    }

    async fn resume_url(&self) -> Result<String, NodeError> {
        Ok(format!(
            "http://localhost:7878/resume/test-{}",
            self.node.id
        ))
    }

    fn chat_store(&self) -> &dyn ChatStore {
        &*self.chat
    }

    fn http(&self) -> &reqwest::Client {
        &self.http
    }

    fn stream_text(&self, text: &str) {
        self.recorded().streamed.push(text.into());
    }

    fn log(&self, level: LogLevel, message: &str) {
        self.recorded().logs.push(LogEntry {
            level,
            message: message.into(),
        });
    }

    fn cancelled(&self) -> &CancellationToken {
        &self.cancel
    }
}
