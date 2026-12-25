//! Errors of the AI client and the step, and how they map to [`ironpipe_core::NodeError`].

use std::time::Duration;

use ironpipe_core::NodeError;
use serde_json::json;

/// Longest provider message kept in an error.
pub(crate) const MAX_MESSAGE_CHARS: usize = 500;

/// A failed call to an AI provider.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AiError {
    /// The credential or client settings cannot be used.
    #[error("{0}")]
    Config(String),
    /// The output schema is not a valid JSON Schema, or uses remote references.
    #[error("The output schema is not valid JSON Schema: {0}")]
    InvalidSchema(String),
    /// The provider answered with an error status.
    #[error("{}", provider_message(*status, message))]
    Provider {
        /// HTTP status code.
        status: u16,
        /// Short, sanitized text from the provider.
        message: String,
        /// How long the provider asked to wait, from `Retry-After`.
        retry_after: Option<Duration>,
    },
    /// The provider reported an error inside a successful response stream.
    #[error("The AI provider reported an error: {0}")]
    StreamError(String),
    /// The request could not reach the provider.
    #[error("Could not reach the AI provider: {0}")]
    Transport(String),
    /// The provider did not answer within the timeout.
    #[error("The AI provider took too long to respond. Try again or increase the timeout.")]
    Timeout,
    /// The step was cancelled.
    #[error("The AI request was cancelled.")]
    Cancelled,
    /// The provider's response did not have the expected shape.
    #[error("The AI provider sent an unexpected response: {0}")]
    Protocol(String),
    /// The structured reply still did not match the schema after one repair.
    #[error("The AI reply did not match the schema: {}", .problems.join("; "))]
    InvalidOutput {
        /// What was wrong with the final reply.
        problems: Vec<String>,
    },
}

fn provider_message(status: u16, message: &str) -> String {
    let base = if message.trim().is_empty() {
        format!("The AI provider returned HTTP {status}.")
    } else {
        format!("The AI provider returned HTTP {status}: {}", message.trim())
    };
    let guidance = match status {
        401 | 403 => " Check the API key in the credential.",
        408 | 425 | 429 | 500..=599 => " Try again later.",
        _ => "",
    };
    format!("{base}{guidance}")
}

impl From<AiError> for NodeError {
    fn from(error: AiError) -> Self {
        match error {
            AiError::Config(message) => NodeError::new("ai_config", message),
            AiError::InvalidSchema(message) => NodeError::new(
                "ai_invalid_schema",
                format!("The output schema is not valid JSON Schema: {message}"),
            ),
            AiError::Provider {
                status,
                message,
                retry_after,
            } => {
                let (code, retryable) = match status {
                    401 | 403 => ("ai_auth", false),
                    429 => ("ai_rate_limited", true),
                    408 | 425 | 500..=599 => ("ai_unavailable", true),
                    _ => ("ai_request_rejected", false),
                };
                let mut node = NodeError::new(code, provider_message(status, &message));
                node.retryable = retryable;
                node.retry_after = retry_after;
                node
            }
            AiError::StreamError(message) => NodeError::new(
                "ai_provider_error",
                format!("The AI provider reported an error: {message}"),
            ),
            AiError::Transport(message) => NodeError::new(
                "ai_network",
                format!("Could not reach the AI provider: {message}"),
            )
            .retryable(),
            AiError::Timeout => NodeError::new(
                "ai_timeout",
                "The AI provider took too long to respond. Try again or increase the timeout.",
            )
            .retryable(),
            AiError::Cancelled => NodeError::new("cancelled", "The AI request was cancelled."),
            AiError::Protocol(message) => NodeError::new(
                "ai_bad_response",
                format!("The AI provider sent an unexpected response: {message}"),
            ),
            AiError::InvalidOutput { problems } => NodeError::new(
                "ai_invalid_output",
                format!(
                    "The AI reply did not match the schema: {}",
                    problems.join("; ")
                ),
            )
            .with_details(json!({ "problems": problems })),
        }
    }
}

/// Keeps at most `max` characters of `text`, adding an ellipsis when it was cut.
pub(crate) fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}
