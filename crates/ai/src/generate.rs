//! Higher-level generation with structured output, validation, and one repair attempt.

use ironpipe_core::store::ChatMessage;
use jsonschema::Validator;
use serde_json::Value;

use crate::{
    client::{AiClient, ChatRequest, ChatResponse, PromptMessage, ResponseFormat, Usage},
    error::{AiError, MAX_MESSAGE_CHARS, truncate_chars},
};

/// What the model should return.
#[derive(Debug, Clone, PartialEq)]
pub enum OutputFormat {
    /// Plain text.
    Text,
    /// A JSON value that must match this JSON Schema.
    JsonSchema(Value),
}

/// A generation request built from step parameters and conversation memory.
#[derive(Debug, Clone, PartialEq)]
pub struct GenerateRequest {
    /// Model name.
    pub model: String,
    /// System prompt, if any.
    pub system: Option<String>,
    /// Earlier conversation messages, oldest first.
    pub history: Vec<ChatMessage>,
    /// The new user message.
    pub message: String,
    /// Sampling temperature, if set.
    pub temperature: Option<f64>,
    /// Most output tokens, if set.
    pub max_output_tokens: Option<u32>,
    /// Text or a schema-validated JSON value.
    pub output: OutputFormat,
}

/// The result of a generation request.
#[derive(Debug, Clone, PartialEq)]
pub struct GenerateResult {
    /// The full reply text. For structured output this is the JSON text.
    pub text: String,
    /// The parsed JSON value for structured output.
    pub data: Option<Value>,
    /// The model that answered.
    pub model: String,
    /// Why generation stopped, when reported.
    pub finish_reason: Option<String>,
    /// Token counts, when reported.
    pub usage: Option<Usage>,
}

impl AiClient {
    /// Runs a generation request, handling streaming text and structured output.
    ///
    /// Plain text requests stream and call `on_text` for each delta. Structured output
    /// validates the reply against the schema, makes at most one repair request, and
    /// fails with [`AiError::InvalidOutput`] showing the remaining validation problems.
    /// When a provider rejects native structured output, the request is retried once
    /// with schema instructions and validation only.
    ///
    /// # Errors
    ///
    /// Returns [`AiError::InvalidSchema`] for an unusable schema, and the client errors
    /// from [`AiClient::chat`] or [`AiClient::chat_stream`].
    pub async fn generate<F>(
        &self,
        request: &GenerateRequest,
        on_text: &mut F,
    ) -> Result<GenerateResult, AiError>
    where
        F: FnMut(&str),
    {
        let history = request.history.iter().map(PromptMessage::from_stored);
        let system = request
            .system
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());

        match &request.output {
            OutputFormat::Text => {
                let mut messages = Vec::new();
                if let Some(system) = system {
                    messages.push(PromptMessage::system(system));
                }
                messages.extend(history);
                messages.push(PromptMessage::user(request.message.clone()));
                let mut chat = ChatRequest::new(request.model.clone(), messages);
                chat.temperature = request.temperature;
                chat.max_output_tokens = request.max_output_tokens;
                let response = self.chat_stream(&chat, on_text).await?;
                Ok(GenerateResult {
                    text: response.text,
                    data: None,
                    model: response.model,
                    finish_reason: response.finish_reason,
                    usage: response.usage.filter(|usage| !usage.is_empty()),
                })
            }
            OutputFormat::JsonSchema(schema) => {
                let validator = jsonschema::validator_for(schema).map_err(|error| {
                    AiError::InvalidSchema(truncate_chars(&error.to_string(), MAX_MESSAGE_CHARS))
                })?;
                let instruction = schema_instruction(schema);
                let system_text = match system {
                    Some(system) => format!("{system}\n\n{instruction}"),
                    None => instruction,
                };
                let mut messages = vec![PromptMessage::system(system_text)];
                messages.extend(history);
                messages.push(PromptMessage::user(request.message.clone()));

                let mut chat = ChatRequest::new(request.model.clone(), messages);
                chat.temperature = request.temperature;
                chat.max_output_tokens = request.max_output_tokens;
                chat.response_format = Some(ResponseFormat::JsonSchema {
                    name: "response".into(),
                    schema: schema.clone(),
                    strict: true,
                });

                let mut use_native = true;
                let first = match self.chat(&chat).await {
                    Ok(response) => response,
                    Err(AiError::Provider {
                        status, message, ..
                    }) if is_unsupported_structured(status, &message) => {
                        use_native = false;
                        let mut fallback = chat.clone();
                        fallback.response_format = None;
                        self.chat(&fallback).await?
                    }
                    Err(error) => return Err(error),
                };

                let first_problems = match validate_reply(&first.text, &validator) {
                    Ok(data) => {
                        return Ok(generate_result(first, Some(data)));
                    }
                    Err(problems) => problems,
                };

                // One repair attempt: replay the invalid reply and list the problems.
                let mut repair_messages = chat.messages.clone();
                repair_messages.push(PromptMessage::assistant(first.text));
                repair_messages.push(PromptMessage::user(repair_instruction(&first_problems)));
                let mut repair = ChatRequest::new(request.model.clone(), repair_messages);
                repair.temperature = request.temperature;
                repair.max_output_tokens = request.max_output_tokens;
                if use_native {
                    repair.response_format = chat.response_format;
                }
                let second = self.chat(&repair).await?;
                match validate_reply(&second.text, &validator) {
                    Ok(data) => Ok(generate_result(second, Some(data))),
                    Err(problems) => Err(AiError::InvalidOutput { problems }),
                }
            }
        }
    }
}

fn generate_result(response: ChatResponse, data: Option<Value>) -> GenerateResult {
    GenerateResult {
        text: response.text,
        data,
        model: response.model,
        finish_reason: response.finish_reason,
        usage: response.usage.filter(|usage| !usage.is_empty()),
    }
}

fn schema_instruction(schema: &Value) -> String {
    let schema_text = serde_json::to_string_pretty(schema).unwrap_or_else(|_| schema.to_string());
    format!(
        "Reply with only a JSON value that matches this JSON Schema. Do not include markdown \
         fences or any text before or after the JSON.\n\nSchema:\n{schema_text}"
    )
}

fn repair_instruction(problems: &[String]) -> String {
    let mut text = String::from(
        "Your previous reply did not match the required JSON Schema. Fix these problems and \
         reply with only the corrected JSON value:\n",
    );
    for problem in problems {
        text.push_str("- ");
        text.push_str(problem);
        text.push('\n');
    }
    text
}

fn is_unsupported_structured(status: u16, message: &str) -> bool {
    if !matches!(status, 400 | 404 | 422 | 501) {
        return false;
    }
    let lower = message.to_ascii_lowercase();
    const NEEDLES: &[&str] = &[
        "response_format",
        "response format",
        "json_schema",
        "json schema",
        "structured output",
        "structured_output",
        "unsupported",
        "not supported",
        "unknown field",
        "extra fields",
        "unrecognized",
        "invalid schema",
        "schema",
    ];
    NEEDLES.iter().any(|needle| lower.contains(needle))
}

const MAX_PROBLEMS: usize = 3;

fn validate_reply(text: &str, validator: &Validator) -> Result<Value, Vec<String>> {
    let candidate = parse_json_reply(text).map_err(|problem| vec![problem])?;
    let mut problems: Vec<String> = Vec::new();
    let mut total = 0usize;
    for error in validator.iter_errors(&candidate) {
        total += 1;
        if problems.len() < MAX_PROBLEMS {
            let path = error.instance_path();
            let message = error.to_string();
            let text = if path.as_str().is_empty() {
                message
            } else {
                format!("{}: {message}", path.as_str())
            };
            problems.push(truncate_chars(&text, MAX_MESSAGE_CHARS));
        }
    }
    if total > MAX_PROBLEMS {
        problems.push(format!("and {} more", total - MAX_PROBLEMS));
    }
    if problems.is_empty() {
        Ok(candidate)
    } else {
        Err(problems)
    }
}

fn parse_json_reply(text: &str) -> Result<Value, String> {
    let cleaned = strip_code_fence(text.trim());
    serde_json::from_str(cleaned).map_err(|error| format!("The reply is not valid JSON: {error}"))
}

fn strip_code_fence(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("```") else {
        return text;
    };
    let body = rest.split_once('\n').map_or(rest, |(_, body)| body);
    let body = body.trim_end();
    body.strip_suffix("```").map_or(text, |inner| inner.trim())
}

#[cfg(test)]
mod tests {
    use super::strip_code_fence;

    #[test]
    fn strips_a_fence_only_when_complete() {
        assert_eq!(strip_code_fence("{\"a\":1}"), "{\"a\":1}");
        assert_eq!(strip_code_fence("```json\n{\"a\":1}\n```"), "{\"a\":1}");
        assert_eq!(strip_code_fence("```\n{\"a\":1}\n```"), "{\"a\":1}");
        assert_eq!(strip_code_fence("```json\n{\"a\":1}"), "```json\n{\"a\":1}");
    }
}
