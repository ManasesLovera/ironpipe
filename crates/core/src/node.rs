use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{
    Credential, Item, NodeDescriptor, NodeError, NodeSpec, ParamIssue, PortMap, RunId, RunMode,
    TriggerResponse, WorkflowId, store::ChatStore,
};

/// A step type.
#[async_trait]
pub trait Node: Send + Sync + 'static {
    /// Describes the step.
    fn descriptor(&self) -> &NodeDescriptor;

    /// Step-specific checks of unresolved parameters, beyond what the descriptor says.
    /// The parameters may be incomplete or of any shape; this must not panic.
    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let _ = params;
        Vec::new()
    }

    /// Output names; dynamic for steps such as Switch. Gets unresolved parameters of any
    /// shape and must not panic. `error` is added by the engine, not listed here.
    fn outputs(&self, params: &Value) -> Vec<String>;

    /// Runs the step.
    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError>;

    /// Continues a suspended step. `input` is the input it was first run with.
    /// Only steps that suspend override this; the default returns an error.
    async fn resume(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
        data: ResumeData,
    ) -> Result<NodeOutcome, NodeError> {
        let _ = (ctx, input, data);
        Err(NodeError::new(
            "not_resumable",
            format!(
                "The step type {} cannot be resumed.",
                self.descriptor().node_type
            ),
        ))
    }
}

/// The result of running a step.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeOutcome {
    /// Items by output name.
    Output(PortMap),
    /// Pause until resumed.
    Suspend(SuspendRequest),
}

/// What a suspended step waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuspendKind {
    /// A point in time.
    Timer,
    /// A call to the resume URL.
    Webhook,
    /// A form submission.
    Form,
    /// An approval decision.
    Approval,
    /// A child run to finish.
    ChildRun,
}

/// A request to pause a step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuspendRequest {
    /// What is awaited.
    pub kind: SuspendKind,
    /// When to wake: the timer's time, or the timeout of other kinds.
    pub wake_at: Option<DateTime<Utc>>,
    /// What a public resume page shows. Must not contain secrets.
    pub page: Value,
}

/// Why a suspended step continues.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ResumeData {
    /// The awaited time came.
    Timer,
    /// The wait timed out.
    TimedOut,
    /// Data sent to the resume URL.
    Submitted(Value),
    /// The child run ended.
    ChildFinished(Value),
}

/// Facts about the current run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunInfo {
    /// The run.
    pub run_id: RunId,
    /// Its workflow.
    pub workflow_id: WorkflowId,
    /// The workflow's name.
    pub workflow_name: String,
    /// How the run was started.
    pub mode: RunMode,
    /// The trigger step it started at.
    pub trigger_node: String,
    /// When it started.
    pub started_at: DateTime<Utc>,
    /// The calling run, for child runs.
    pub parent_run_id: Option<RunId>,
    /// 0 for a run without a parent.
    pub depth: u32,
}

/// Severity of a step log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    /// Details.
    Debug,
    /// Normal messages.
    Info,
    /// Something unexpected.
    Warn,
    /// A failure.
    Error,
}

/// A line of a step's log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Severity.
    pub level: LogLevel,
    /// Text.
    pub message: String,
}

/// What a step can reach while it runs.
#[async_trait]
pub trait NodeContext: Send + Sync {
    /// The current run.
    fn run(&self) -> &RunInfo;

    /// The current step, with unresolved parameters.
    fn node(&self) -> &NodeSpec;

    /// The parameters resolved for one input item, with defaults filled in
    /// (see [`crate::resolve_params`]). Items are numbered across all inputs in port
    /// name order.
    async fn params(&self, item_index: usize) -> Result<Value, NodeError>;

    /// Decrypts a credential.
    async fn credential(&self, id: &str) -> Result<Credential, NodeError>;

    /// Runs a script for one item, or for all items with `None`. Its `console.log` lines
    /// are added to the step's log, also when it fails.
    async fn run_script(&self, source: &str, item_index: Option<usize>)
    -> Result<Value, NodeError>;

    /// Starts a child run. The engine decides whether the caller must suspend.
    async fn run_workflow(
        &self,
        id: WorkflowId,
        items: Vec<Item>,
        wait: bool,
    ) -> Result<ChildRun, NodeError>;

    /// Answers the trigger. Only the first response of a run counts; later calls
    /// succeed and are logged as a warning.
    async fn respond(&self, response: TriggerResponse) -> Result<(), NodeError>;

    /// Creates the resume URL for this step; call before suspending.
    async fn resume_url(&self) -> Result<String, NodeError>;

    /// Conversation memory.
    fn chat_store(&self) -> &dyn ChatStore;

    /// The shared HTTP client.
    fn http(&self) -> &reqwest::Client;

    /// Sends partial text, such as streamed AI output, to live listeners.
    fn stream_text(&self, text: &str);

    /// Adds a line to the step's log.
    fn log(&self, level: LogLevel, message: &str);

    /// Cancelled when the step should stop.
    fn cancelled(&self) -> &CancellationToken;
}

/// The result of starting a child run.
#[derive(Debug, Clone, PartialEq)]
pub enum ChildRun {
    /// It finished; these are its output items.
    Finished(Vec<Item>),
    /// It was started and the caller does not wait.
    Started(RunId),
    /// The caller waits for it and must suspend with [`SuspendKind::ChildRun`].
    Waiting(RunId),
}
