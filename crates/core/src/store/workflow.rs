use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::StoreError;
use crate::{RunId, RunStatus, VersionId, Workflow, WorkflowId};

/// A workflow with its draft.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkflowRecord {
    /// ID.
    pub id: WorkflowId,
    /// The draft; its `name` is the workflow's name. It may have validation problems.
    pub draft: Workflow,
    /// Starts at 1 and grows by 1 each time the draft is saved or restored.
    pub revision: u64,
    /// The active version, if published.
    pub published_version_id: Option<VersionId>,
    /// Archived workflows are hidden and never published.
    pub archived: bool,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Time of the last change.
    pub updated_at: DateTime<Utc>,
}

/// The latest run of a workflow, as shown in the workflow list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkflowLastRun {
    /// ID.
    pub id: RunId,
    /// Status.
    pub status: RunStatus,
    /// When it started; `None` while queued.
    pub started_at: Option<DateTime<Utc>>,
}

/// A row of the workflow list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkflowSummary {
    /// ID.
    pub id: WorkflowId,
    /// Name.
    pub name: String,
    /// Draft revision.
    pub revision: u64,
    /// The active version, if published.
    pub published_version_id: Option<VersionId>,
    /// Whether it is archived.
    pub archived: bool,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Time of the last change.
    pub updated_at: DateTime<Utc>,
    /// The stored run created last, in any mode. Ties go to the highest ID.
    pub last_run: Option<WorkflowLastRun>,
}

/// Order of the workflow list. Ties are broken by ID in the same direction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowSort {
    /// Most recently changed first.
    #[default]
    Updated,
    /// Newest first.
    Created,
    /// By name, ignoring ASCII case, ascending.
    Name,
}

/// Which workflows to list.
#[derive(Debug, Clone, Default)]
pub struct WorkflowFilter {
    /// Text the name contains, ignoring ASCII case.
    pub search: Option<String>,
    /// List archived workflows instead of the others.
    pub archived: bool,
    /// Order.
    pub sort: WorkflowSort,
    /// Rows to skip.
    pub offset: u64,
    /// Most rows to return.
    pub limit: u32,
}

/// One page of workflows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkflowPage {
    /// The rows.
    pub workflows: Vec<WorkflowSummary>,
    /// Matching rows on all pages.
    pub total: u64,
}

/// What a trigger step listens for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    /// Started by hand.
    Manual,
    /// An HTTP call.
    Webhook,
    /// A time.
    Schedule,
    /// A form page.
    Form,
    /// A chat page.
    Chat,
    /// A Telegram message.
    Telegram,
    /// Another workflow.
    WorkflowCall,
    /// Another workflow failing.
    Error,
}

/// A trigger to activate on publish.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerSpec {
    /// The trigger step.
    pub node_id: String,
    /// Kind.
    pub kind: TriggerKind,
    /// HTTP method, for webhooks.
    pub method: Option<String>,
    /// Public path. `(kind, method, path)` is unique among active triggers that have a
    /// path, where two absent methods are equal.
    pub path: Option<String>,
}

/// An active trigger of a published workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActiveTrigger {
    /// The workflow.
    pub workflow_id: WorkflowId,
    /// The published version.
    pub version_id: VersionId,
    /// The trigger.
    #[serde(flatten)]
    pub trigger: TriggerSpec,
}

/// Which active triggers to find. Unset fields match everything.
#[derive(Debug, Clone, Default)]
pub struct TriggerFilter {
    /// Kind.
    pub kind: Option<TriggerKind>,
    /// Exact method.
    pub method: Option<String>,
    /// Exact path.
    pub path: Option<String>,
    /// Workflow.
    pub workflow_id: Option<WorkflowId>,
}

/// A request to publish the draft.
#[derive(Debug, Clone)]
pub struct Publish {
    /// The workflow.
    pub workflow_id: WorkflowId,
    /// The revision the caller validated.
    pub expected_revision: u64,
    /// ID of the new version.
    pub version_id: VersionId,
    /// Version name.
    pub name: String,
    /// Version description.
    pub description: String,
    /// Triggers that replace the workflow's active ones.
    pub triggers: Vec<TriggerSpec>,
    /// Publish time.
    pub now: DateTime<Utc>,
}

/// A row of the version list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VersionSummary {
    /// ID.
    pub id: VersionId,
    /// The workflow.
    pub workflow_id: WorkflowId,
    /// 1 for the first version, then counting up.
    pub number: u64,
    /// Name.
    pub name: String,
    /// Description.
    pub description: String,
    /// Publish time.
    pub created_at: DateTime<Utc>,
}

/// An immutable published version.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkflowVersion {
    /// Its metadata.
    #[serde(flatten)]
    pub summary: VersionSummary,
    /// The definition.
    pub definition: Workflow,
}

/// Drafts, versions, and active triggers.
#[async_trait]
pub trait WorkflowStore: Send + Sync {
    /// Creates a workflow at revision 1. [`StoreError::AlreadyExists`] for a used ID.
    async fn create_workflow(
        &self,
        id: WorkflowId,
        draft: Workflow,
        now: DateTime<Utc>,
    ) -> Result<WorkflowRecord, StoreError>;

    /// Reads a workflow, archived or not.
    async fn get_workflow(&self, id: WorkflowId) -> Result<Option<WorkflowRecord>, StoreError>;

    /// Lists workflows.
    async fn list_workflows(&self, filter: &WorkflowFilter) -> Result<WorkflowPage, StoreError>;

    /// Saves the draft and increments the revision, only if the revision is still
    /// `expected_revision`; otherwise [`StoreError::RevisionConflict`]. Of concurrent
    /// saves with one revision, exactly one succeeds.
    async fn save_draft(
        &self,
        id: WorkflowId,
        expected_revision: u64,
        draft: Workflow,
        now: DateTime<Utc>,
    ) -> Result<WorkflowRecord, StoreError>;

    /// Archives or unarchives a workflow. Archiving also unpublishes it.
    async fn set_archived(
        &self,
        id: WorkflowId,
        archived: bool,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError>;

    /// Creates a version from the draft, marks it published, and replaces the active
    /// triggers. Errors: [`StoreError::RevisionConflict`], [`StoreError::Conflict`] when
    /// archived, and [`StoreError::PathConflict`] when another workflow, or another
    /// trigger in the request, has a path.
    async fn publish(&self, publish: Publish) -> Result<WorkflowVersion, StoreError>;

    /// Removes the active triggers and the published mark. Versions remain.
    async fn unpublish(&self, id: WorkflowId, now: DateTime<Utc>) -> Result<(), StoreError>;

    /// Versions of a workflow, highest number first.
    async fn list_versions(&self, id: WorkflowId) -> Result<Vec<WorkflowVersion>, StoreError>;

    /// Reads a version.
    async fn get_version(&self, id: VersionId) -> Result<Option<WorkflowVersion>, StoreError>;

    /// Copies a version of this workflow into the draft as a new revision, with the same
    /// revision check as [`WorkflowStore::save_draft`].
    async fn restore_version(
        &self,
        id: WorkflowId,
        version_id: VersionId,
        expected_revision: u64,
        now: DateTime<Utc>,
    ) -> Result<WorkflowRecord, StoreError>;

    /// Active triggers ordered by workflow ID, then step ID.
    async fn find_active_triggers(
        &self,
        filter: &TriggerFilter,
    ) -> Result<Vec<ActiveTrigger>, StoreError>;
}
