//! The agent runtime: one turn of a configured agent, as `plan/AGENTS.md` describes.

mod budget;
mod exa;
mod guardrails;
mod history;
mod model;
mod tools;
mod turn;

use std::{fmt, sync::Arc, time::Duration};

use ironpipe_core::{
    Agent, AgentMessage, AgentWorkflowRunner, CancellationToken, Clock, CredentialResolver,
    UsageBucket, store::Store,
};

use crate::client::DEFAULT_TIMEOUT;

pub use budget::DEFAULT_BUDGET_MESSAGE;
pub use tools::select_trigger;

/// Who wrote an explicit history message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryRole {
    /// The person.
    User,
    /// The model.
    Assistant,
}

/// An earlier message supplied by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryMessage {
    /// Author.
    pub role: HistoryRole,
    /// Text.
    pub content: String,
}

/// The input of one turn.
#[derive(Debug, Clone)]
pub struct TurnRequest {
    /// The agent that answers.
    pub agent: Agent,
    /// A channel kind, `test`, or `schedule`.
    pub channel: String,
    /// Identifies the conversation within the channel.
    pub session_key: String,
    /// The other party, stored on a new session.
    pub external_user: Option<String>,
    /// The user's text.
    pub input: String,
    /// Used instead of the stored session memory when set.
    pub history: Option<Vec<HistoryMessage>>,
    /// Added to the agent's instructions, for system messages of API clients.
    pub extra_instructions: Option<String>,
    /// Stops the turn.
    pub cancel: CancellationToken,
}

/// Progress of a turn. The end of a turn is the return value of
/// [`AgentRuntime::run_turn`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnEvent {
    /// Reply text to append.
    Text(String),
    /// A tool started.
    ToolStart {
        /// Tool name.
        name: String,
    },
    /// A tool finished.
    ToolEnd {
        /// Tool name.
        name: String,
        /// Whether it gave a result.
        ok: bool,
    },
    /// The turn failed.
    Error {
        /// Safe to show to the user.
        message: String,
    },
}

/// How a finished turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnStatus {
    /// The model answered.
    Completed,
    /// A guardrail replaced the reply.
    Blocked,
    /// A budget limit was reached.
    BudgetStopped,
}

/// A finished turn.
#[derive(Debug, Clone)]
pub struct TurnOutcome {
    /// The stored final assistant message.
    pub message: AgentMessage,
    /// The reply text.
    pub text: String,
    /// The model that answered, if one did.
    pub model: Option<String>,
    /// Tokens and model calls of the whole turn.
    pub usage: UsageBucket,
    /// Every message stored by the turn, in order.
    pub messages: Vec<AgentMessage>,
    /// How the turn ended.
    pub status: TurnStatus,
}

/// Why a turn failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnErrorKind {
    /// The agent has no primary model.
    NoModel,
    /// No model could answer.
    Model,
    /// The reply stopped after part of it was sent.
    Interrupted,
    /// The model kept asking for tools.
    TooManyToolRounds,
    /// The caller cancelled.
    Cancelled,
    /// Storage failed.
    Storage,
}

/// A failed turn. The text is safe to show.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct TurnError {
    /// What kind of failure.
    pub kind: TurnErrorKind,
    /// What to tell the user.
    pub message: String,
}

/// Runs agent turns. Clones share the services.
#[derive(Clone)]
pub struct AgentRuntime {
    store: Arc<dyn Store>,
    credentials: Arc<dyn CredentialResolver>,
    http: reqwest::Client,
    workflows: Arc<dyn AgentWorkflowRunner>,
    clock: Arc<dyn Clock>,
    model_timeout: Duration,
}

impl fmt::Debug for AgentRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentRuntime").finish_non_exhaustive()
    }
}

impl AgentRuntime {
    /// Creates a runtime from the server's services.
    #[must_use]
    pub fn new(
        store: Arc<dyn Store>,
        credentials: Arc<dyn CredentialResolver>,
        http: reqwest::Client,
        workflows: Arc<dyn AgentWorkflowRunner>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            store,
            credentials,
            http,
            workflows,
            clock,
            model_timeout: DEFAULT_TIMEOUT,
        }
    }

    /// Sets the timeout of one model call. The default is [`DEFAULT_TIMEOUT`].
    #[must_use]
    pub fn with_model_timeout(mut self, timeout: Duration) -> Self {
        self.model_timeout = timeout;
        self
    }
}
