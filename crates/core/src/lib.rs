//! Types, traits, errors, the step registry, and the test kit. No I/O.
//!
//! Every other ironpipe crate builds against this one. The contracts are described in
//! `plan/ARCHITECTURE.md`; the `testkit` feature adds in-memory fakes of them.

mod clock;
mod credential;
mod descriptor;
mod error;
mod ids;
mod item;
pub mod limits;
mod node;
mod registry;
mod run;
mod scope;
pub mod store;
mod validate;
mod workflow;

#[cfg(feature = "testkit")]
pub mod testkit;

pub use async_trait::async_trait;
pub use tokio::sync::broadcast;
pub use tokio_util::sync::CancellationToken;

pub use clock::{Clock, SystemClock};
pub use credential::{Credential, CredentialResolver, Secret};
pub use descriptor::{
    NodeDescriptor, NodeGroup, ParamField, ParamIssue, ParamKind, SelectOption, ShowWhen,
};
pub use error::{CredentialError, EngineError, NodeError, ScriptError, ScriptErrorKind};
pub use ids::{
    CredentialId, InvalidId, RunId, SessionId, SuspensionId, TokenId, VersionId, WorkflowId,
};
pub use item::{Item, JsonMap, MAIN_PORT, PortMap};
pub use node::{
    ChildRun, LogEntry, LogLevel, Node, NodeContext, NodeOutcome, ResumeData, RunInfo, SuspendKind,
    SuspendRequest,
};
pub use registry::NodeRegistry;
pub use run::{
    ParentRun, ResponseBody, ResponseFuture, ResultFuture, RunError, RunEvent, RunEventKind,
    RunHandle, RunLauncher, RunMode, RunReporter, RunRequest, RunResult, RunStatus, StepStatus,
    StepSummary, TriggerResponse,
};
pub use scope::{
    Scope, ScopeRun, ScopeWorkflow, ScriptEngine, ScriptOutput, StepData, resolve_params,
};
pub use validate::{Issue, ValidationReport, validate};
pub use workflow::{
    Backoff, ERROR_PORT, Edge, FORMAT_VERSION, NodeSpec, OnError, ParseError, Position, Retry,
    SaveRuns, Settings, Workflow,
};
