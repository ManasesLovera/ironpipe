use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::StoreError;
use crate::{
    Item, LogEntry, NodeError, ParentRun, PortMap, RunError, RunId, RunMode, RunStatus, StepStatus,
    VersionId, Workflow, WorkflowId,
};

/// A run to create, in status `queued`. Holds everything needed to start it later.
#[derive(Debug, Clone, PartialEq)]
pub struct NewRun {
    /// ID.
    pub id: RunId,
    /// The workflow, which must exist.
    pub workflow_id: WorkflowId,
    /// The published version, or `None` for a draft.
    pub version_id: Option<VersionId>,
    /// The run's own copy of the definition.
    pub definition: Workflow,
    /// Trigger step.
    pub trigger_node: String,
    /// Mode.
    pub mode: RunMode,
    /// Items of the trigger, kept for queued recovery and retry.
    pub input: Vec<Item>,
    /// Run only up to this step.
    pub target_node: Option<String>,
    /// Earlier outputs by step ID, used instead of running those steps.
    pub reuse: BTreeMap<String, PortMap>,
    /// Set for child runs.
    pub parent: Option<ParentRun>,
    /// When set, unique among stored runs, for example `error:<run id>`.
    pub dedupe_key: Option<String>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
}

/// A stored run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRecord {
    /// What it was created with.
    pub run: NewRun,
    /// Status.
    pub status: RunStatus,
    /// Set when it failed.
    pub error: Option<RunError>,
    /// First time it was `running`.
    pub started_at: Option<DateTime<Utc>>,
    /// When it reached a terminal status.
    pub ended_at: Option<DateTime<Utc>>,
}

/// The saved state of one step, without which a run cannot be resumed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRecord {
    /// The step.
    pub node_id: String,
    /// Order in the run, assigned by the engine.
    pub seq: u64,
    /// Status.
    pub status: StepStatus,
    /// Attempts made.
    pub attempts: u32,
    /// Input by port, with known secrets redacted.
    pub input: PortMap,
    /// Output by port, once there is one.
    pub output: Option<PortMap>,
    /// Set when it failed.
    pub error: Option<NodeError>,
    /// Log lines.
    pub logs: Vec<LogEntry>,
    /// Start time; `None` for skipped steps.
    pub started_at: Option<DateTime<Utc>>,
    /// End time.
    pub ended_at: Option<DateTime<Utc>>,
}

/// A run with its steps.
#[derive(Debug, Clone, PartialEq)]
pub struct RunState {
    /// The run.
    pub run: RunRecord,
    /// Steps in `seq` order.
    pub steps: Vec<StepRecord>,
}

/// A row of the run list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunSummary {
    /// ID.
    pub id: RunId,
    /// Workflow.
    pub workflow_id: WorkflowId,
    /// The workflow name in the run's definition.
    pub workflow_name: String,
    /// Published version.
    pub version_id: Option<VersionId>,
    /// Trigger step.
    pub trigger_node: String,
    /// Mode.
    pub mode: RunMode,
    /// Status.
    pub status: RunStatus,
    /// Calling run.
    pub parent_run_id: Option<RunId>,
    /// Set when it failed.
    pub error: Option<RunError>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Start time.
    pub started_at: Option<DateTime<Utc>>,
    /// End time.
    pub ended_at: Option<DateTime<Utc>>,
}

/// The position after a row of the run list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCursor {
    /// Creation time of the last row.
    pub created_at: DateTime<Utc>,
    /// Its ID.
    pub id: RunId,
}

/// Which runs to list. Unset fields match everything.
#[derive(Debug, Clone, Default)]
pub struct RunFilter {
    /// Workflow.
    pub workflow_id: Option<WorkflowId>,
    /// Trigger step.
    pub trigger_node: Option<String>,
    /// Any of these statuses; empty for all.
    pub statuses: Vec<RunStatus>,
    /// Mode.
    pub mode: Option<RunMode>,
    /// Calling run.
    pub parent_run_id: Option<RunId>,
    /// Created at or after.
    pub created_from: Option<DateTime<Utc>>,
    /// Created before.
    pub created_before: Option<DateTime<Utc>>,
    /// Continue after this row.
    pub after: Option<RunCursor>,
    /// Most rows to return.
    pub limit: u32,
}

/// One page of runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunPage {
    /// Newest first, by creation time then ID.
    pub runs: Vec<RunSummary>,
    /// Set when more rows follow.
    pub next: Option<RunCursor>,
}

/// Runs and their steps.
#[async_trait]
pub trait RunStore: Send + Sync {
    /// Creates a queued run. [`StoreError::AlreadyExists`] for a used ID or dedupe key,
    /// [`StoreError::NotFound`] without the workflow.
    async fn create_run(&self, run: NewRun) -> Result<(), StoreError>;

    /// Changes the status and replaces the error. `at` becomes `started_at` on the first
    /// `running` and `ended_at` on a terminal status, which also cancels the run's
    /// unclaimed suspensions. A run in a terminal status never changes:
    /// [`StoreError::Conflict`].
    async fn set_run_status(
        &self,
        id: RunId,
        status: RunStatus,
        error: Option<RunError>,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError>;

    /// Inserts or replaces the record of `(run, node_id)`, at step start and end.
    async fn save_step(&self, run: RunId, step: StepRecord) -> Result<(), StoreError>;

    /// The run with all its steps, read at one point in time.
    async fn load_run(&self, id: RunId) -> Result<Option<RunState>, StoreError>;

    /// Lists runs.
    async fn list_runs(&self, filter: &RunFilter) -> Result<RunPage, StoreError>;

    /// Deletes a finished run with its steps and suspensions; [`StoreError::Conflict`]
    /// while it is active. Child runs stay.
    async fn delete_run(&self, id: RunId) -> Result<(), StoreError>;

    /// Deletes up to `limit` finished runs that ended before `cutoff`, oldest first, and
    /// returns how many. Active and waiting runs stay.
    async fn delete_runs_ended_before(
        &self,
        cutoff: DateTime<Utc>,
        limit: u32,
    ) -> Result<u64, StoreError>;

    /// Runs that are `queued` or `running`, oldest first. Call at startup.
    async fn find_interrupted(&self) -> Result<Vec<RunRecord>, StoreError>;
}
