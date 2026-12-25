use std::{fmt, time::Duration};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::{LogEntry, store::StoreError, validate::Issue};

/// Why a step failed. The message is shown to the user and must not contain secrets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[error("{code}: {message}")]
pub struct NodeError {
    /// A stable, machine-readable code, such as `interrupted`.
    pub code: String,
    /// What happened and how to fix it.
    pub message: String,
    /// Whether the step's retry setting applies.
    pub retryable: bool,
    /// The shortest wait before the next attempt, if the other side asked for one.
    #[serde(
        rename = "retry_after_ms",
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "ser_millis",
        deserialize_with = "de_millis"
    )]
    pub retry_after: Option<Duration>,
    /// Extra data for the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

fn ser_millis<S: Serializer>(value: &Option<Duration>, s: S) -> Result<S::Ok, S::Error> {
    value
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .serialize(s)
}

fn de_millis<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Duration>, D::Error> {
    Ok(Option::<u64>::deserialize(d)?.map(Duration::from_millis))
}

impl NodeError {
    /// Creates an error that is not retried.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
            retry_after: None,
            details: None,
        }
    }

    /// Marks the error as retryable.
    #[must_use]
    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }

    /// Sets the shortest wait before the next attempt.
    #[must_use]
    pub fn with_retry_after(mut self, wait: Duration) -> Self {
        self.retry_after = Some(wait);
        self
    }

    /// Adds extra data.
    #[must_use]
    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
}

/// What kind of script failure happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptErrorKind {
    /// The source does not parse.
    Syntax,
    /// The code threw, or returned a value that cannot be used.
    Runtime,
    /// The time limit passed.
    Timeout,
    /// The memory or stack limit was reached.
    Memory,
    /// The result is too large.
    OutputTooLarge,
    /// The run was cancelled.
    Cancelled,
}

impl ScriptErrorKind {
    /// The [`NodeError`] code for this kind.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Syntax => "script_syntax",
            Self::Runtime => "script_runtime",
            Self::Timeout => "script_timeout",
            Self::Memory => "script_memory",
            Self::OutputTooLarge => "script_output_too_large",
            Self::Cancelled => "cancelled",
        }
    }
}

/// A failed expression or script.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, thiserror::Error)]
pub struct ScriptError {
    /// What went wrong.
    pub kind: ScriptErrorKind,
    /// The description.
    pub message: String,
    /// Line in the user's source, starting at 1.
    pub line: Option<u32>,
    /// Column in the user's source, starting at 1.
    pub column: Option<u32>,
    /// `console.log` lines written before the failure, in order. The conversion to
    /// [`NodeError`] drops them, so a [`crate::NodeContext`] adds them to the step log
    /// first.
    #[serde(default)]
    pub logs: Vec<LogEntry>,
}

impl ScriptError {
    /// Creates an error without a position.
    pub fn new(kind: ScriptErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            line: None,
            column: None,
            logs: Vec::new(),
        }
    }
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        match (self.line, self.column) {
            (Some(line), Some(column)) => write!(f, " (line {line}, column {column})"),
            (Some(line), None) => write!(f, " (line {line})"),
            _ => Ok(()),
        }
    }
}

impl From<ScriptError> for NodeError {
    fn from(error: ScriptError) -> Self {
        let details = serde_json::json!({ "line": error.line, "column": error.column });
        Self::new(error.kind.code(), error.to_string()).with_details(details)
    }
}

/// Why a credential could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CredentialError {
    /// No credential has this ID.
    #[error("The credential {0} does not exist. Choose another one in the step.")]
    NotFound(String),
    /// The stored value cannot be decrypted with the current key.
    #[error("The credential cannot be decrypted. Check the encryption key.")]
    Decrypt,
    /// Reading the credential failed.
    #[error("The credential could not be read: {0}")]
    Unavailable(String),
}

impl From<CredentialError> for NodeError {
    fn from(error: CredentialError) -> Self {
        let code = match error {
            CredentialError::NotFound(_) => "credential_not_found",
            CredentialError::Decrypt => "credential_decrypt",
            CredentialError::Unavailable(_) => "credential_unavailable",
        };
        Self::new(code, error.to_string())
    }
}

impl From<StoreError> for NodeError {
    fn from(error: StoreError) -> Self {
        let retryable = matches!(error, StoreError::Backend(_));
        let mut node = Self::new("storage", error.to_string());
        node.retryable = retryable;
        node
    }
}

/// Why the engine refused or failed a request.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum EngineError {
    /// The workflow, run, or suspension does not exist.
    #[error("{0} was not found")]
    NotFound(String),
    /// The request cannot be run.
    #[error("{message}")]
    Invalid {
        /// The summary.
        message: String,
        /// Validation problems, if any.
        issues: Vec<Issue>,
    },
    /// The run or suspension is not in a state that allows this.
    #[error("{0}")]
    Conflict(String),
    /// The engine is stopping and accepts no new work.
    #[error("the engine is shutting down")]
    ShuttingDown,
    /// Storage failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// An unexpected failure.
    #[error("internal error: {0}")]
    Internal(String),
}
