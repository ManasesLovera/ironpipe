//! Runs: statuses, requests, events, responses, and the launcher.

use std::{collections::BTreeMap, future::Future, pin::Pin};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, oneshot};

use crate::{
    EngineError, Item, LogEntry, NodeError, PortMap, ResumeData, RunId, SuspensionId, VersionId,
    Workflow, WorkflowId,
};

macro_rules! text_enum {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident => $text:literal),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($(#[$vdoc])* $variant),*
        }

        impl $name {
            /// The stored and serialized text.
            #[must_use]
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),*
                }
            }
        }

        impl std::str::FromStr for $name {
            type Err = crate::InvalidId;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                match text {
                    $($text => Ok(Self::$variant),)*
                    _ => Err(crate::InvalidId),
                }
            }
        }
    };
}

text_enum!(
    /// Status of a run.
    RunStatus {
        /// Not started yet.
        Queued => "queued",
        /// Executing.
        Running => "running",
        /// Only suspended steps remain.
        Waiting => "waiting",
        /// Ended well.
        Success => "success",
        /// Ended with an error.
        Failed => "failed",
        /// Stopped by the owner or a parent.
        Cancelled => "cancelled",
    }
);

impl RunStatus {
    /// Whether the run has ended and can no longer change.
    #[must_use]
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Success | Self::Failed | Self::Cancelled)
    }
}

text_enum!(
    /// Status of a step in a run.
    StepStatus {
        /// Executing.
        Running => "running",
        /// Suspended.
        Waiting => "waiting",
        /// Ended well.
        Success => "success",
        /// Ended with an error.
        Failed => "failed",
        /// All incoming edges were skipped.
        Skipped => "skipped",
        /// Stopped before it ended.
        Cancelled => "cancelled",
    }
);

text_enum!(
    /// How a run was started. Child runs inherit the parent's mode.
    RunMode {
        /// Started by the owner from the editor or command line.
        Manual => "manual",
        /// One test event for a draft.
        Test => "test",
        /// Started by a published trigger.
        Published => "published",
        /// An error workflow. Its failure never starts another one.
        Error => "error",
    }
);

/// The body of a trigger response.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ResponseBody {
    /// No body.
    #[default]
    Empty,
    /// A JSON body.
    Json(Value),
    /// A plain text body.
    Text(String),
    /// A redirect to this location.
    Redirect(String),
}

/// The answer to whoever started a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriggerResponse {
    /// HTTP status.
    pub status: u16,
    /// Header names and values, in order.
    pub headers: Vec<(String, String)>,
    /// Body.
    pub body: ResponseBody,
}

/// Why a run failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunError {
    /// The failed step, if one caused it.
    pub node_id: Option<String>,
    /// The error.
    pub error: NodeError,
}

/// Links a child run to the step that started it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParentRun {
    /// The calling run.
    pub run_id: RunId,
    /// The calling step.
    pub node_id: String,
    /// The child's depth; 1 for a direct child.
    pub depth: u32,
}

/// A request to start a run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRequest {
    /// The run's ID. Choose it first to subscribe before starting. If the store already
    /// has a queued run with this ID, such as one made by
    /// [`crate::store::ScheduleStore::fire`], that run is started.
    pub run_id: RunId,
    /// The workflow.
    pub workflow_id: WorkflowId,
    /// The published version, or `None` for a draft.
    pub version_id: Option<VersionId>,
    /// The definition to run; the run keeps its own copy.
    pub definition: Workflow,
    /// The trigger step to start at.
    pub trigger_node: String,
    /// How the run was started.
    pub mode: RunMode,
    /// Items the trigger passes on.
    pub input: Vec<Item>,
    /// Run only up to this step.
    pub target_node: Option<String>,
    /// Earlier outputs by step ID, used instead of running those steps.
    pub reuse: BTreeMap<String, PortMap>,
    /// Set for child runs.
    pub parent: Option<ParentRun>,
    /// Makes starting idempotent (see [`crate::store::NewRun::dedupe_key`]).
    pub dedupe_key: Option<String>,
}

/// The end of a run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunResult {
    /// A terminal status.
    pub status: RunStatus,
    /// Items of the last finished step.
    pub output: Vec<Item>,
    /// Set when the run failed.
    pub error: Option<RunError>,
}

/// Completes with the trigger response, or `None` if the run ended without one.
pub type ResponseFuture = Pin<Box<dyn Future<Output = Option<TriggerResponse>> + Send>>;

/// Completes when the run reaches a terminal status. A waiting run is not finished.
pub type ResultFuture = Pin<Box<dyn Future<Output = Result<RunResult, EngineError>> + Send>>;

/// A started run. Dropping it does not cancel the run.
pub struct RunHandle {
    /// The run.
    pub run_id: RunId,
    /// The trigger response.
    pub response: ResponseFuture,
    /// The final result.
    pub result: ResultFuture,
}

impl std::fmt::Debug for RunHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunHandle")
            .field("run_id", &self.run_id)
            .finish_non_exhaustive()
    }
}

/// The engine's side of a [`RunHandle`].
#[derive(Debug)]
pub struct RunReporter {
    response: Option<oneshot::Sender<TriggerResponse>>,
    result: oneshot::Sender<Result<RunResult, EngineError>>,
}

impl RunReporter {
    /// Sends the trigger response. Returns `false` if one was already sent.
    pub fn respond(&mut self, response: TriggerResponse) -> bool {
        match self.response.take() {
            Some(sender) => {
                // The caller may have stopped listening, which is fine.
                let _ = sender.send(response);
                true
            }
            None => false,
        }
    }

    /// Reports the end of the run.
    pub fn finish(self, result: Result<RunResult, EngineError>) {
        // The caller may have stopped listening, which is fine.
        let _ = self.result.send(result);
    }
}

impl RunHandle {
    /// Creates a connected reporter and handle. Dropping the reporter without finishing
    /// makes the result [`EngineError::ShuttingDown`].
    #[must_use]
    pub fn channel(run_id: RunId) -> (RunReporter, Self) {
        let (response_tx, response_rx) = oneshot::channel();
        let (result_tx, result_rx) = oneshot::channel();
        let reporter = RunReporter {
            response: Some(response_tx),
            result: result_tx,
        };
        let handle = Self {
            run_id,
            response: Box::pin(async { response_rx.await.ok() }),
            result: Box::pin(async { result_rx.await.unwrap_or(Err(EngineError::ShuttingDown)) }),
        };
        (reporter, handle)
    }
}

/// The state of one step, without its data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepSummary {
    /// The step.
    pub node_id: String,
    /// Order in the run.
    pub seq: u64,
    /// Status.
    pub status: StepStatus,
    /// Item counts per output.
    pub item_counts: BTreeMap<String, usize>,
    /// Active time.
    pub duration_ms: Option<u64>,
    /// Set when it failed.
    pub error: Option<NodeError>,
}

/// What happened in a run. The serialized `type` field names the variant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunEventKind {
    /// The state so far; starts every event stream.
    Snapshot {
        /// Run status.
        status: RunStatus,
        /// Steps in `seq` order.
        steps: Vec<StepSummary>,
    },
    /// The run began executing.
    RunStarted,
    /// A step began an attempt.
    StepStarted {
        /// The step.
        node_id: String,
        /// Order in the run.
        seq: u64,
        /// Attempt, starting at 1.
        attempt: u32,
    },
    /// A step logged a line.
    StepLog {
        /// The step.
        node_id: String,
        /// The line.
        entry: LogEntry,
    },
    /// A step streamed partial text.
    StepText {
        /// The step.
        node_id: String,
        /// The text.
        text: String,
    },
    /// A step ended; its fields are those of the summary.
    StepFinished(StepSummary),
    /// The run is waiting.
    RunWaiting,
    /// The run ended.
    RunFinished {
        /// A terminal status.
        status: RunStatus,
        /// Set when it failed.
        error: Option<RunError>,
    },
}

/// A live event of a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunEvent {
    /// Increases with every event of a run.
    pub id: u64,
    /// The run.
    pub run_id: RunId,
    /// When it happened.
    pub at: DateTime<Utc>,
    /// What happened.
    #[serde(flatten)]
    pub kind: RunEventKind,
}

/// Starts and controls runs. Implemented by the engine.
#[async_trait]
pub trait RunLauncher: Send + Sync {
    /// Stores and queues a run.
    async fn start(&self, request: RunRequest) -> Result<RunHandle, EngineError>;

    /// Claims a suspension and continues its run. Exactly one of several concurrent
    /// calls succeeds; the others get [`EngineError::Conflict`].
    async fn resume(&self, suspension: SuspensionId, data: ResumeData) -> Result<(), EngineError>;

    /// Cancels an active run; [`EngineError::Conflict`] if it already ended.
    async fn cancel(&self, run: RunId) -> Result<(), EngineError>;

    /// Events sent after this call. A receiver that falls behind loses the oldest ones,
    /// so it never slows the run.
    fn subscribe(&self, run: RunId) -> broadcast::Receiver<RunEvent>;
}
