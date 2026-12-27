//! LLM client and the `ai.generate` step.
//!
//! The client speaks the OpenAI chat completions protocol, so it works with OpenAI,
//! Ollama, and other compatible providers. The step adds conversation memory through
//! `ChatStore`, schema validation with at most one repair attempt, and live text through
//! `NodeContext::stream_text`.

pub mod agent;
mod client;
mod error;
mod generate;
mod step;

use ironpipe_core::NodeRegistry;

pub use client::{
    AiClient, ChatRequest, ChatResponse, DEFAULT_TIMEOUT, PromptMessage, PromptRole,
    ResponseFormat, ToolDefinition, Usage, list_models,
};
pub use error::AiError;
pub use generate::{GenerateRequest, GenerateResult, OutputFormat};

/// Adds the AI step to the registry.
pub fn register(registry: &mut NodeRegistry) {
    step::register(registry);
}
