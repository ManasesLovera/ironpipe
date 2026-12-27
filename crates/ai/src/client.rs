//! The OpenAI-compatible chat completions and models client.

use std::{collections::BTreeMap, fmt, future::Future, time::Duration};

use eventsource_stream::{EventStreamError, Eventsource};
use futures_util::StreamExt;
use ironpipe_core::{
    AgentMessageId, AgentToolCall, CancellationToken, Credential, Secret,
    store::{ChatMessage, ChatRole},
};
use reqwest::{
    Client, Response,
    header::{ACCEPT, CONTENT_TYPE, RETRY_AFTER},
};
use serde::Serialize;
use serde_json::{Value, json};
use url::Url;

use crate::error::{AiError, MAX_MESSAGE_CHARS, truncate_chars};

/// Default timeout for a whole request, including reading a stream.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// Longest wait taken from `Retry-After`.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(300);

/// Most bytes read from an error response body.
const ERROR_BODY_LIMIT: usize = 16 * 1024;

/// Who wrote a prompt message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptRole {
    /// Instructions.
    System,
    /// The person.
    User,
    /// The model.
    Assistant,
    /// The result of a tool call.
    Tool,
}

impl From<ChatRole> for PromptRole {
    fn from(role: ChatRole) -> Self {
        match role {
            ChatRole::System => Self::System,
            ChatRole::User => Self::User,
            ChatRole::Assistant => Self::Assistant,
        }
    }
}

/// One message sent to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptMessage {
    /// Who wrote it.
    pub role: PromptRole,
    /// Its text.
    pub content: String,
    /// Tools an assistant message asked for.
    pub tool_calls: Vec<AgentToolCall>,
    /// The call a tool message answers.
    pub tool_call_id: Option<String>,
}

impl PromptMessage {
    fn text(role: PromptRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    /// A system message with instructions.
    #[must_use]
    pub fn system(content: impl Into<String>) -> Self {
        Self::text(PromptRole::System, content)
    }

    /// A user message.
    #[must_use]
    pub fn user(content: impl Into<String>) -> Self {
        Self::text(PromptRole::User, content)
    }

    /// An earlier assistant reply.
    #[must_use]
    pub fn assistant(content: impl Into<String>) -> Self {
        Self::text(PromptRole::Assistant, content)
    }

    /// An assistant message that asked for tools.
    #[must_use]
    pub fn tool_request(content: impl Into<String>, tool_calls: Vec<AgentToolCall>) -> Self {
        Self {
            tool_calls,
            ..Self::text(PromptRole::Assistant, content)
        }
    }

    /// The result of the tool call with this ID.
    #[must_use]
    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            tool_call_id: Some(tool_call_id.into()),
            ..Self::text(PromptRole::Tool, content)
        }
    }

    /// The message from a stored conversation.
    #[must_use]
    pub fn from_stored(message: &ChatMessage) -> Self {
        Self::text(message.role.into(), message.content.clone())
    }

    fn wire(&self) -> Value {
        let role = match self.role {
            PromptRole::System => "system",
            PromptRole::User => "user",
            PromptRole::Assistant => "assistant",
            PromptRole::Tool => "tool",
        };
        let mut message = json!({ "role": role, "content": self.content });
        if !self.tool_calls.is_empty() {
            if self.content.is_empty() {
                message["content"] = Value::Null;
            }
            message["tool_calls"] = self
                .tool_calls
                .iter()
                .map(|call| {
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": { "name": call.name, "arguments": call.arguments },
                    })
                })
                .collect();
        }
        if let Some(id) = &self.tool_call_id {
            message["tool_call_id"] = json!(id);
        }
        message
    }
}

/// A function the model may call.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolDefinition {
    /// Function name.
    pub name: String,
    /// What the model is told about it.
    pub description: String,
    /// JSON Schema of the arguments.
    pub parameters: Value,
}

/// A structured output request sent to the provider.
#[derive(Debug, Clone, PartialEq)]
pub enum ResponseFormat {
    /// Asks the provider to follow a JSON Schema.
    JsonSchema {
        /// Name sent with the schema.
        name: String,
        /// The JSON Schema.
        schema: Value,
        /// Whether the provider must enforce the schema strictly.
        strict: bool,
    },
}

impl ResponseFormat {
    fn wire(&self) -> Value {
        match self {
            Self::JsonSchema {
                name,
                schema,
                strict,
            } => json!({
                "type": "json_schema",
                "json_schema": {
                    "name": name,
                    "schema": schema,
                    "strict": strict,
                }
            }),
        }
    }
}

/// One chat completions request.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    /// Model name.
    pub model: String,
    /// Messages in order.
    pub messages: Vec<PromptMessage>,
    /// Sampling temperature, if set.
    pub temperature: Option<f64>,
    /// Most output tokens, if set.
    pub max_output_tokens: Option<u32>,
    /// Native structured output request, if any.
    pub response_format: Option<ResponseFormat>,
    /// Tools the model may call.
    pub tools: Vec<ToolDefinition>,
    /// The `tool_choice` value; `"auto"` when unset. Sent only with tools.
    pub tool_choice: Option<Value>,
}

impl ChatRequest {
    /// A plain text request.
    #[must_use]
    pub fn new(model: impl Into<String>, messages: Vec<PromptMessage>) -> Self {
        Self {
            model: model.into(),
            messages,
            temperature: None,
            max_output_tokens: None,
            response_format: None,
            tools: Vec::new(),
            tool_choice: None,
        }
    }

    fn wire(&self, stream: bool) -> Value {
        let messages: Vec<Value> = self.messages.iter().map(PromptMessage::wire).collect();
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": stream,
        });
        if stream {
            body["stream_options"] = json!({ "include_usage": true });
        }
        if let Some(temperature) = self.temperature.filter(|value| value.is_finite()) {
            body["temperature"] = json!(temperature);
        }
        if let Some(max) = self.max_output_tokens {
            body["max_tokens"] = json!(max);
        }
        if let Some(format) = &self.response_format {
            body["response_format"] = format.wire();
        }
        if !self.tools.is_empty() {
            body["tools"] = self
                .tools
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.parameters,
                        },
                    })
                })
                .collect();
            body["tool_choice"] = self.tool_choice.clone().unwrap_or_else(|| json!("auto"));
        }
        body
    }
}

/// Token counts reported by the provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Usage {
    /// Input tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u64>,
    /// Output tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u64>,
    /// Sum of both.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
}

impl Usage {
    /// Whether no token count was reported.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.prompt_tokens.is_none()
            && self.completion_tokens.is_none()
            && self.total_tokens.is_none()
    }
}

/// The result of a chat completions request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatResponse {
    /// The full reply text.
    pub text: String,
    /// The model that answered.
    pub model: String,
    /// Why generation stopped, when reported.
    pub finish_reason: Option<String>,
    /// Token counts, when reported.
    pub usage: Option<Usage>,
    /// Tools the model asked for, in order.
    pub tool_calls: Vec<AgentToolCall>,
}

/// Joins tool calls sent whole or as fragments.
#[derive(Default)]
struct ToolCalls {
    calls: Vec<AgentToolCall>,
    /// The position in `calls` of each provider index.
    by_index: BTreeMap<u64, usize>,
}

impl ToolCalls {
    fn add(&mut self, value: &Value) -> Result<(), AiError> {
        let entries = match value {
            Value::Null => return Ok(()),
            Value::Array(entries) => entries,
            _ => return Err(AiError::Protocol("the tool calls were not a list".into())),
        };
        for entry in entries {
            let entry = entry
                .as_object()
                .ok_or_else(|| AiError::Protocol("a tool call was not a JSON object".into()))?;
            let index = entry.get("index").and_then(Value::as_u64);
            let id = entry
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty());
            let known = match index {
                Some(index) => self.by_index.get(&index).copied(),
                None => self.calls.len().checked_sub(1),
            };
            // A different ID means a new call, even where the position repeats.
            let known = known.filter(|&at| {
                id.is_none_or(|id| self.calls[at].id.is_empty() || self.calls[at].id == id)
            });
            let at = known.unwrap_or_else(|| {
                self.calls.push(AgentToolCall {
                    id: String::new(),
                    name: String::new(),
                    arguments: String::new(),
                });
                self.calls.len() - 1
            });
            if let Some(index) = index {
                self.by_index.insert(index, at);
            }
            let call = &mut self.calls[at];
            if let Some(id) = id {
                id.clone_into(&mut call.id);
            }
            let Some(function) = entry.get("function").and_then(Value::as_object) else {
                continue;
            };
            if call.name.is_empty()
                && let Some(name) = function.get("name").and_then(Value::as_str)
            {
                name.clone_into(&mut call.name);
            }
            match function.get("arguments") {
                None | Some(Value::Null) => {}
                Some(Value::String(piece)) => call.arguments.push_str(piece),
                Some(object @ Value::Object(_)) => call.arguments.push_str(&object.to_string()),
                Some(_) => {
                    return Err(AiError::Protocol(
                        "the tool call arguments were not text".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<AgentToolCall>, AiError> {
        for call in &mut self.calls {
            if call.name.is_empty() {
                return Err(AiError::Protocol("a tool call had no name".into()));
            }
            if call.id.is_empty() {
                call.id = format!("call_{}", AgentMessageId::new());
            }
        }
        Ok(self.calls)
    }
}

/// A client for any OpenAI-compatible chat completions API.
///
/// Clone it cheaply; clones share the HTTP client and settings.
#[derive(Clone)]
pub struct AiClient {
    base_url: Url,
    api_key: Option<Secret>,
    http: Client,
    timeout: Duration,
    cancel: CancellationToken,
}

impl fmt::Debug for AiClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut base = self.base_url.clone();
        base.set_query(None);
        base.set_fragment(None);
        let _ = base.set_username("");
        let _ = base.set_password(None);
        f.debug_struct("AiClient")
            .field("base_url", &base.as_str())
            .field("api_key", &self.api_key)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl AiClient {
    /// Creates a client from a base URL such as `https://api.openai.com/v1`.
    ///
    /// # Errors
    ///
    /// Returns [`AiError::Config`] when the base URL is empty, is not an http or https
    /// URL, or has no host.
    pub fn new(base_url: &str, api_key: Option<&str>, http: Client) -> Result<Self, AiError> {
        let base_url = base_url.trim();
        if base_url.is_empty() {
            return Err(AiError::Config(
                "The AI credential has no base URL. Add one in the credential settings.".into(),
            ));
        }
        let mut url = Url::parse(base_url).map_err(|_| {
            AiError::Config(
                "The AI credential's base URL is not valid. Check it in the credential settings."
                    .into(),
            )
        })?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err(AiError::Config(
                "The AI credential's base URL must start with http:// or https:// and include a \
                 host."
                    .into(),
            ));
        }
        url.set_query(None);
        url.set_fragment(None);
        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        let api_key = api_key
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(Secret::new);
        Ok(Self {
            base_url: url,
            api_key,
            http,
            timeout: DEFAULT_TIMEOUT,
            cancel: CancellationToken::new(),
        })
    }

    /// Creates a client from an `ai` credential, keeping its base URL and optional key.
    ///
    /// # Errors
    ///
    /// Returns [`AiError::Config`] when the credential is not of type `ai` or its base URL
    /// is unusable.
    pub fn from_credential(credential: &Credential, http: Client) -> Result<Self, AiError> {
        if credential.credential_type != "ai" {
            return Err(AiError::Config(
                "Choose an AI credential. This credential is of another type.".into(),
            ));
        }
        Self::new(
            credential.field("base_url").unwrap_or_default(),
            credential.field("api_key"),
            http,
        )
    }

    /// Sets the timeout for a whole request, including reading a stream. The default is
    /// [`DEFAULT_TIMEOUT`].
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sets the cancellation token that stops requests and streams.
    #[must_use]
    pub fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }

    fn endpoint(&self, path: &str) -> Result<Url, AiError> {
        self.base_url
            .join(path)
            .map_err(|_| AiError::Config("The AI credential's base URL is not valid.".into()))
    }

    async fn wait<F: Future>(&self, future: F) -> Result<F::Output, AiError> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(AiError::Cancelled),
            output = future => Ok(output),
        }
    }

    fn sanitize(&self, text: &str) -> String {
        let redacted = match &self.api_key {
            Some(key) if !key.expose().is_empty() => text.replace(key.expose(), "[redacted]"),
            _ => text.to_owned(),
        };
        truncate_chars(redacted.trim(), MAX_MESSAGE_CHARS)
    }

    fn transport(&self, error: reqwest::Error) -> AiError {
        if error.is_timeout() {
            return AiError::Timeout;
        }
        let message = self.sanitize(&error.without_url().to_string());
        AiError::Transport(if message.is_empty() {
            "connection failed".into()
        } else {
            message
        })
    }

    fn request(&self, method: reqwest::Method, url: Url, accept: &str) -> reqwest::RequestBuilder {
        let mut request = self.http.request(method, url).header(ACCEPT, accept);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key.expose());
        }
        request
    }

    async fn post_json(&self, url: Url, body: &Value, stream: bool) -> Result<Response, AiError> {
        let accept = if stream {
            "text/event-stream"
        } else {
            "application/json"
        };
        let response = self
            .wait(
                self.request(reqwest::Method::POST, url, accept)
                    .header(CONTENT_TYPE, "application/json")
                    .json(body)
                    .send(),
            )
            .await?
            .map_err(|error| self.transport(error))?;
        if !response.status().is_success() {
            return Err(self.provider_error(response).await);
        }
        Ok(response)
    }

    async fn read_limited(&self, mut response: Response, limit: usize) -> Result<Vec<u8>, AiError> {
        let mut body = Vec::new();
        while body.len() < limit {
            match self.wait(response.chunk()).await? {
                Ok(Some(chunk)) => {
                    let remaining = limit - body.len();
                    body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
                }
                Ok(None) | Err(_) => break,
            }
        }
        Ok(body)
    }

    async fn provider_error(&self, response: Response) -> AiError {
        let status = response.status().as_u16();
        let retry_after = parse_retry_after(response.headers());
        let body = match self.read_limited(response, ERROR_BODY_LIMIT).await {
            Ok(body) => body,
            Err(error) => return error,
        };
        let text = String::from_utf8_lossy(&body);
        let message = self.sanitize(&extract_error_message(&text));
        AiError::Provider {
            status,
            message,
            retry_after,
        }
    }

    fn error_from_value(&self, error: &Value) -> String {
        let message = extract_message_from_value(error);
        let sanitized = self.sanitize(&message);
        if sanitized.is_empty() {
            "unknown error".into()
        } else {
            sanitized
        }
    }

    fn parse_usage(&self, value: &Value) -> Result<Usage, AiError> {
        let object = value
            .as_object()
            .ok_or_else(|| AiError::Protocol("the response usage was not an object".into()))?;
        let count = |key: &str| -> Result<Option<u64>, AiError> {
            match object.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(value) => value.as_u64().map(Some).ok_or_else(|| {
                    AiError::Protocol(format!("the usage field {key} was not a whole number"))
                }),
            }
        };
        Ok(Usage {
            prompt_tokens: count("prompt_tokens")?,
            completion_tokens: count("completion_tokens")?,
            total_tokens: count("total_tokens")?,
        })
    }

    fn parse_chat_response(&self, value: &Value, model: &str) -> Result<ChatResponse, AiError> {
        let object = value
            .as_object()
            .ok_or_else(|| AiError::Protocol("the response was not a JSON object".into()))?;
        if let Some(error) = object.get("error").filter(|error| !error.is_null()) {
            return Err(AiError::StreamError(self.error_from_value(error)));
        }
        let choices = object
            .get("choices")
            .and_then(Value::as_array)
            .ok_or_else(|| AiError::Protocol("the response had no choices".into()))?;
        let choice = choices
            .first()
            .ok_or_else(|| AiError::Protocol("the response had no choices".into()))?
            .as_object()
            .ok_or_else(|| AiError::Protocol("the response choice was not a JSON object".into()))?;
        let message = choice
            .get("message")
            .and_then(Value::as_object)
            .ok_or_else(|| AiError::Protocol("the response choice had no message".into()))?;
        let text = match message.get("content") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Null) | None => String::new(),
            Some(_) => {
                return Err(AiError::Protocol(
                    "the response message content was not text".into(),
                ));
            }
        };
        let finish_reason = match choice.get("finish_reason") {
            Some(Value::String(reason)) => Some(reason.clone()),
            Some(Value::Null) | None => None,
            Some(_) => {
                return Err(AiError::Protocol(
                    "the response finish_reason was not text".into(),
                ));
            }
        };
        let model = object
            .get("model")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(model)
            .to_owned();
        let usage = match object.get("usage") {
            Some(value) if !value.is_null() => Some(self.parse_usage(value)?),
            _ => None,
        };
        let mut tool_calls = ToolCalls::default();
        if let Some(calls) = message.get("tool_calls") {
            tool_calls.add(calls)?;
        }
        Ok(ChatResponse {
            text,
            model,
            finish_reason,
            usage,
            tool_calls: tool_calls.finish()?,
        })
    }

    /// Lists the model names the provider reports.
    ///
    /// # Errors
    ///
    /// Returns [`AiError::Provider`] for an HTTP error status,
    /// [`AiError::Protocol`] for a malformed reply, [`AiError::Timeout`],
    /// [`AiError::Cancelled`], or [`AiError::Transport`].
    pub async fn list_models(&self) -> Result<Vec<String>, AiError> {
        let future = async {
            let url = self.endpoint("models")?;
            let response = self
                .wait(
                    self.request(reqwest::Method::GET, url, "application/json")
                        .send(),
                )
                .await?
                .map_err(|error| self.transport(error))?;
            if !response.status().is_success() {
                return Err(self.provider_error(response).await);
            }
            let bytes = self
                .wait(response.bytes())
                .await?
                .map_err(|error| self.transport(error))?;
            let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
                AiError::Protocol(format!("the models response was not valid JSON ({error})"))
            })?;
            let object = value.as_object().ok_or_else(|| {
                AiError::Protocol("the models response was not a JSON object".into())
            })?;
            if let Some(error) = object.get("error").filter(|error| !error.is_null()) {
                return Err(AiError::StreamError(self.error_from_value(error)));
            }
            let data = object
                .get("data")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::Protocol("the models response had no data list".into()))?;
            let mut models = Vec::with_capacity(data.len());
            for entry in data {
                let id = entry
                    .as_object()
                    .and_then(|entry| entry.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| AiError::Protocol("a model entry had no id text".into()))?;
                models.push(id.to_owned());
            }
            Ok(models)
        };
        tokio::time::timeout(self.timeout, future)
            .await
            .map_err(|_| AiError::Timeout)?
    }

    /// Sends a chat completions request without streaming.
    ///
    /// # Errors
    ///
    /// Returns [`AiError::Provider`] for an HTTP error status,
    /// [`AiError::Protocol`] for a malformed reply, [`AiError::Timeout`],
    /// [`AiError::Cancelled`], or [`AiError::Transport`].
    pub async fn chat(&self, request: &ChatRequest) -> Result<ChatResponse, AiError> {
        let future = async {
            let url = self.endpoint("chat/completions")?;
            let body = request.wire(false);
            let response = self.post_json(url, &body, false).await?;
            let bytes = self
                .wait(response.bytes())
                .await?
                .map_err(|error| self.transport(error))?;
            let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
                AiError::Protocol(format!("the response was not valid JSON ({error})"))
            })?;
            self.parse_chat_response(&value, &request.model)
        };
        tokio::time::timeout(self.timeout, future)
            .await
            .map_err(|_| AiError::Timeout)?
    }

    /// Sends a streaming chat completions request.
    ///
    /// Each non-empty text delta is passed to `on_text` as it arrives. If a provider
    /// ignores `stream` and answers with JSON, the whole reply is passed once.
    ///
    /// # Errors
    ///
    /// Returns [`AiError::Provider`] for an HTTP error status,
    /// [`AiError::Protocol`] for malformed stream chunks, [`AiError::Timeout`],
    /// [`AiError::Cancelled`], or [`AiError::Transport`].
    pub async fn chat_stream<F>(
        &self,
        request: &ChatRequest,
        on_text: &mut F,
    ) -> Result<ChatResponse, AiError>
    where
        F: FnMut(&str),
    {
        let future = async {
            let url = self.endpoint("chat/completions")?;
            let body = request.wire(true);
            let response = self.post_json(url, &body, true).await?;
            let is_json = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.to_ascii_lowercase().contains("application/json"));
            if is_json {
                let bytes = self
                    .wait(response.bytes())
                    .await?
                    .map_err(|error| self.transport(error))?;
                let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
                    AiError::Protocol(format!("the response was not valid JSON ({error})"))
                })?;
                let parsed = self.parse_chat_response(&value, &request.model)?;
                if !parsed.text.is_empty() {
                    on_text(&parsed.text);
                }
                return Ok(parsed);
            }
            let mut events = response.bytes_stream().eventsource();
            let mut text = String::new();
            let mut model: Option<String> = None;
            let mut finish_reason: Option<String> = None;
            let mut usage: Option<Usage> = None;
            let mut saw_chunk = false;
            let mut tool_calls = ToolCalls::default();
            loop {
                let next = self.wait(events.next()).await?;
                let Some(item) = next else {
                    break;
                };
                let event = match item {
                    Ok(event) => event,
                    Err(EventStreamError::Transport(error)) => {
                        return Err(self.transport(error));
                    }
                    Err(EventStreamError::Utf8(_)) => {
                        return Err(AiError::Protocol("the stream was not valid UTF-8".into()));
                    }
                    Err(EventStreamError::Parser(_)) => {
                        return Err(AiError::Protocol(
                            "a stream event could not be parsed".into(),
                        ));
                    }
                };
                let data = event.data.trim();
                if data.is_empty() {
                    continue;
                }
                if data == "[DONE]" {
                    break;
                }
                saw_chunk = true;
                let value: Value = serde_json::from_str(data).map_err(|error| {
                    AiError::Protocol(format!("a stream chunk was not valid JSON ({error})"))
                })?;
                let object = value.as_object().ok_or_else(|| {
                    AiError::Protocol("a stream chunk was not a JSON object".into())
                })?;
                if let Some(error) = object.get("error").filter(|error| !error.is_null()) {
                    return Err(AiError::StreamError(self.error_from_value(error)));
                }
                if let Some(name) = object
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                {
                    model = Some(name.to_owned());
                }
                if let Some(value) = object.get("usage").filter(|value| !value.is_null()) {
                    usage = Some(self.parse_usage(value)?);
                }
                match object.get("choices") {
                    Some(Value::Array(choices)) => {
                        if let Some(choice) = choices.first() {
                            let choice = choice.as_object().ok_or_else(|| {
                                AiError::Protocol("a stream choice was not a JSON object".into())
                            })?;
                            match choice.get("finish_reason") {
                                Some(Value::String(reason)) => {
                                    finish_reason = Some(reason.clone());
                                }
                                Some(Value::Null) | None => {}
                                Some(_) => {
                                    return Err(AiError::Protocol(
                                        "a stream choice had a non-text finish_reason".into(),
                                    ));
                                }
                            }
                            match choice.get("delta") {
                                Some(Value::Null) | None => {}
                                Some(Value::Object(delta)) => {
                                    match delta.get("content") {
                                        Some(Value::String(piece)) => {
                                            if !piece.is_empty() {
                                                text.push_str(piece);
                                                on_text(piece);
                                            }
                                        }
                                        Some(Value::Null) | None => {}
                                        Some(_) => {
                                            return Err(AiError::Protocol(
                                                "a stream delta was not text".into(),
                                            ));
                                        }
                                    }
                                    if let Some(calls) = delta.get("tool_calls") {
                                        tool_calls.add(calls)?;
                                    }
                                }
                                Some(_) => {
                                    return Err(AiError::Protocol(
                                        "a stream choice had an invalid delta".into(),
                                    ));
                                }
                            }
                        }
                    }
                    Some(_) => {
                        return Err(AiError::Protocol(
                            "a stream chunk had an invalid choices list".into(),
                        ));
                    }
                    None => {
                        let has_usage = object.get("usage").is_some_and(|value| !value.is_null());
                        if !has_usage {
                            return Err(AiError::Protocol("a stream chunk had no choices".into()));
                        }
                    }
                }
            }
            if !saw_chunk {
                return Err(AiError::Protocol(
                    "the provider sent no reply before the stream ended".into(),
                ));
            }
            Ok(ChatResponse {
                text,
                model: model.unwrap_or_else(|| request.model.clone()),
                finish_reason,
                usage,
                tool_calls: tool_calls.finish()?,
            })
        };
        tokio::time::timeout(self.timeout, future)
            .await
            .map_err(|_| AiError::Timeout)?
    }
}

/// Lists the models available to an `ai` credential.
///
/// # Errors
///
/// Returns [`AiError::Config`] for an unusable credential, or the errors of
/// [`AiClient::list_models`].
pub async fn list_models(credential: &Credential, http: Client) -> Result<Vec<String>, AiError> {
    AiClient::from_credential(credential, http)?
        .list_models()
        .await
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    let wait = if let Ok(seconds) = value.parse::<u64>() {
        Duration::from_secs(seconds)
    } else {
        let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
        (date.with_timezone(&chrono::Utc) - chrono::Utc::now())
            .to_std()
            .ok()?
    };
    if wait.is_zero() {
        return None;
    }
    Some(wait.min(MAX_RETRY_AFTER))
}

fn extract_error_message(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        let message = extract_message_from_value(&value);
        if !message.trim().is_empty() {
            return message;
        }
    }
    body.trim().to_owned()
}

fn extract_message_from_value(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    let Some(object) = value.as_object() else {
        return String::new();
    };
    if let Some(error) = object.get("error") {
        if let Some(text) = error.as_str() {
            return text.to_owned();
        }
        if let Some(message) = error
            .as_object()
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
        {
            return message.to_owned();
        }
    }
    if let Some(message) = object.get("message").and_then(Value::as_str) {
        return message.to_owned();
    }
    if let Some(detail) = object.get("detail").and_then(Value::as_str) {
        return detail.to_owned();
    }
    String::new()
}
