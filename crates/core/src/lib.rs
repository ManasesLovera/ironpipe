//! Types, traits, errors, the step registry, and the test kit. No I/O.
//!
//! Every other ironpipe crate builds against this one. The contracts are described in
//! `plan/ARCHITECTURE.md`; the `testkit` feature adds in-memory fakes of them.

// Before the other modules: `agent` uses its `ids!` macro.
#[macro_use]
mod ids;

mod agent;
mod clock;
mod credential;
mod descriptor;
mod error;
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

pub use agent::{
    Agent, AgentBudget, AgentChannel, AgentChannelId, AgentChannelKind, AgentChunk, AgentChunkId,
    AgentGuardrails, AgentId, AgentKnowledgeFile, AgentMemory, AgentMessage, AgentMessageId,
    AgentModel, AgentRole, AgentSchedule, AgentSession, AgentSessionId, AgentTool, AgentToolCall,
    AgentToolId, AgentToolKind, AgentUpdate, AgentUsage, AgentWebSearch, AgentWorkflowError,
    AgentWorkflowRequest, AgentWorkflowRunner, GuardrailAction, GuardrailSet, JailbreakRule,
    KeywordRule, KnowledgeFileId, KnowledgeFileMeta, MessageView, ModelChoice, NsfwRule,
    RedactRule, SessionView, TopicRule, UrlMode, UrlRule, UsageBucket, parse_agent_update,
    validate_agent,
};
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
