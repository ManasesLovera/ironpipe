//! Storage contracts and their records.
//!
//! Guarantees that hold for every trait here:
//!
//! - Each method is atomic: it applies completely or, on error, not at all, also across
//!   the tables it touches, and concurrent calls behave as if run one after another.
//! - A successful write is visible to every later call.
//! - Times are kept to the millisecond; finer parts may be dropped. Stores never read a
//!   clock: callers pass every time.
//! - Methods that change a missing record give [`StoreError::NotFound`], including
//!   deletes. Reads of one record give `None`.
//!
//! The `testkit` feature has an in-memory implementation and a conformance suite.

mod agent;
mod auth;
mod config;
mod run;
mod suspension;
mod workflow;

pub use agent::{
    AgentKnowledgeStore, AgentSessionStore, AgentStore, AgentUsageStore, ChunkHit, MAX_TOKENS,
    SessionFilter, SessionPage, check_agent_parts, search_tokens,
};
pub use auth::{ApiToken, AuthStore, Owner, Session, TokenHash};
pub use config::{
    ChatMessage, ChatRole, ChatStore, CredentialMeta, CredentialStore, EncryptedBlob,
    ScheduleStore, SettingKey, SettingsStore, SettingsStoreExt, StoredCredential, VariableStore,
};
pub use run::{
    NewRun, RunCursor, RunFilter, RunPage, RunRecord, RunState, RunStore, RunSummary, StepRecord,
};
pub use suspension::{ClaimKey, ClaimOutcome, Suspension, SuspensionStore};
pub use workflow::{
    ActiveTrigger, Publish, TriggerFilter, TriggerKind, TriggerSpec, VersionSummary,
    WorkflowFilter, WorkflowLastRun, WorkflowPage, WorkflowRecord, WorkflowSort, WorkflowStore,
    WorkflowSummary, WorkflowVersion,
};

use crate::WorkflowId;

/// A storage failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// The record does not exist.
    #[error("{entity} {id} was not found")]
    NotFound {
        /// Kind of record, such as `run`.
        entity: &'static str,
        /// Its ID.
        id: String,
    },
    /// The draft changed since it was read.
    #[error("the workflow was changed elsewhere; the current revision is {current}")]
    RevisionConflict {
        /// The stored revision.
        current: u64,
    },
    /// A trigger path is taken.
    #[error("the path {path:?} is already used by the workflow {workflow_name:?}")]
    PathConflict {
        /// The workflow that has the path.
        workflow_id: WorkflowId,
        /// Its name.
        workflow_name: String,
        /// The path.
        path: String,
    },
    /// A record with this unique value exists.
    #[error("{0} already exists")]
    AlreadyExists(&'static str),
    /// The record's state does not allow the change.
    #[error("{0}")]
    Conflict(&'static str),
    /// The database failed. The text must not contain stored values.
    #[error("storage failed: {0}")]
    Backend(String),
}

impl StoreError {
    /// A [`StoreError::NotFound`].
    pub fn not_found(entity: &'static str, id: impl ToString) -> Self {
        Self::NotFound {
            entity,
            id: id.to_string(),
        }
    }
}

macro_rules! store_supertrait {
    ($($part:ident),+) => {
        /// Every store trait together, implemented for any type that has them all.
        pub trait Store: $($part +)+ Send + Sync + 'static {}

        impl<T: $($part +)+ Send + Sync + 'static> Store for T {}
    };
}

store_supertrait!(
    WorkflowStore,
    RunStore,
    SuspensionStore,
    CredentialStore,
    VariableStore,
    ChatStore,
    ScheduleStore,
    AuthStore,
    SettingsStore,
    AgentStore,
    AgentKnowledgeStore,
    AgentSessionStore,
    AgentUsageStore
);
