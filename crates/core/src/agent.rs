//! Agent types, their validation, and the workflow runner contract.
//!
//! The shapes and rules are described in `plan/AGENTS.md`.

use std::{collections::HashSet, fmt, str::FromStr};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{CancellationToken, CredentialId, InvalidId, Issue, Item, JsonMap, WorkflowId};

ids!(
    /// Identifies an agent.
    AgentId,
    /// Identifies an agent's channel.
    AgentChannelId,
    /// Identifies an agent's tool.
    AgentToolId,
    /// Identifies a knowledge file.
    KnowledgeFileId,
    /// Identifies a knowledge chunk.
    AgentChunkId,
    /// Identifies a chat session of an agent.
    AgentSessionId,
    /// Identifies a message of an agent session.
    AgentMessageId,
);

/// A stored agent with its channels and tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// ID.
    pub id: AgentId,
    /// Display name.
    pub name: String,
    /// Unique name used in public URLs.
    pub slug: String,
    /// What the agent is for.
    #[serde(default)]
    pub description: String,
    /// The system prompt.
    #[serde(default)]
    pub instructions: String,
    /// Model selection.
    #[serde(default)]
    pub model: AgentModel,
    /// Session memory.
    #[serde(default)]
    pub memory: AgentMemory,
    /// Web search.
    #[serde(default)]
    pub web_search: AgentWebSearch,
    /// Input and output guardrails.
    #[serde(default)]
    pub guardrails: AgentGuardrails,
    /// Token budget.
    #[serde(default)]
    pub budget: AgentBudget,
    /// Cron schedule.
    #[serde(default)]
    pub schedule: AgentSchedule,
    /// Channels, at most one of each kind.
    #[serde(default)]
    pub channels: Vec<AgentChannel>,
    /// Tools, with names unique within the agent.
    #[serde(default)]
    pub tools: Vec<AgentTool>,
    /// Starts at 1 and grows by 1 with each successful change.
    pub revision: u64,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Time of the last change.
    pub updated_at: DateTime<Utc>,
}

impl Agent {
    /// A new agent with every setting at its default.
    #[must_use]
    pub fn new(
        id: AgentId,
        name: impl Into<String>,
        slug: impl Into<String>,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            slug: slug.into(),
            description: String::new(),
            instructions: String::new(),
            model: AgentModel::default(),
            memory: AgentMemory::default(),
            web_search: AgentWebSearch::default(),
            guardrails: AgentGuardrails::default(),
            budget: AgentBudget::default(),
            schedule: AgentSchedule::default(),
            channels: Vec::new(),
            tools: Vec::new(),
            revision: 1,
            created_at: now,
            updated_at: now,
        }
    }

    /// The editable fields, with the current revision.
    #[must_use]
    pub fn to_update(&self) -> AgentUpdate {
        AgentUpdate {
            revision: self.revision,
            name: self.name.clone(),
            slug: self.slug.clone(),
            description: self.description.clone(),
            instructions: self.instructions.clone(),
            model: self.model.clone(),
            memory: self.memory.clone(),
            web_search: self.web_search.clone(),
            guardrails: self.guardrails.clone(),
            budget: self.budget.clone(),
            schedule: self.schedule.clone(),
            channels: self.channels.clone(),
            tools: self.tools.clone(),
        }
    }
}

/// A replacement of every editable field of an agent.
///
/// Every field is required, so that a partial body cannot erase settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentUpdate {
    /// The revision the change is based on.
    pub revision: u64,
    /// Display name.
    pub name: String,
    /// Unique name used in public URLs.
    pub slug: String,
    /// What the agent is for.
    pub description: String,
    /// The system prompt.
    pub instructions: String,
    /// Model selection.
    pub model: AgentModel,
    /// Session memory.
    pub memory: AgentMemory,
    /// Web search.
    pub web_search: AgentWebSearch,
    /// Input and output guardrails.
    pub guardrails: AgentGuardrails,
    /// Token budget.
    pub budget: AgentBudget,
    /// Cron schedule.
    pub schedule: AgentSchedule,
    /// Channels. Those missing here are deleted.
    pub channels: Vec<AgentChannel>,
    /// Tools. Those missing here are deleted.
    pub tools: Vec<AgentTool>,
}

/// Reads an ID that may be `null` or empty text.
fn optional_credential<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<CredentialId>, D::Error> {
    match Option::<String>::deserialize(deserializer)? {
        Some(text) if !text.is_empty() => text.parse().map(Some).map_err(D::Error::custom),
        _ => Ok(None),
    }
}

/// Which models answer, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentModel {
    /// Tried first. `None` until the owner picks a model.
    pub primary: Option<ModelChoice>,
    /// Tried in order after the primary.
    pub fallbacks: Vec<ModelChoice>,
    /// Sampling temperature, 0 to 2.
    pub temperature: f64,
    /// Most tokens a response may have.
    pub max_output_tokens: Option<u32>,
}

impl Default for AgentModel {
    fn default() -> Self {
        Self {
            primary: None,
            fallbacks: Vec::new(),
            temperature: 0.7,
            max_output_tokens: None,
        }
    }
}

/// A model of one provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelChoice {
    /// An `ai` credential.
    #[serde(default, deserialize_with = "optional_credential")]
    pub credential_id: Option<CredentialId>,
    /// The provider's model name.
    pub model: String,
}

/// Whether earlier messages of a session are part of a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentMemory {
    /// Whether history is included.
    pub enabled: bool,
    /// Most earlier messages included.
    pub limit: u32,
}

impl Default for AgentMemory {
    fn default() -> Self {
        Self {
            enabled: true,
            limit: 20,
        }
    }
}

/// Web search through Exa.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentWebSearch {
    /// Whether the model gets the `web_search` tool.
    pub enabled: bool,
    /// An `exa` credential.
    #[serde(deserialize_with = "optional_credential")]
    pub credential_id: Option<CredentialId>,
    /// Results per search.
    pub max_results: u32,
}

impl Default for AgentWebSearch {
    fn default() -> Self {
        Self {
            enabled: false,
            credential_id: None,
            max_results: 5,
        }
    }
}

/// Checks on what goes into and comes out of the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentGuardrails {
    /// The reply when a turn is blocked.
    pub block_message: String,
    /// Runs on the user's text.
    pub input: GuardrailSet,
    /// Runs on the final assistant text.
    pub output: GuardrailSet,
}

impl Default for AgentGuardrails {
    fn default() -> Self {
        Self {
            block_message: "Sorry, I cannot help with that request.".into(),
            input: GuardrailSet::default(),
            output: GuardrailSet::default(),
        }
    }
}

/// The rules of one direction.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GuardrailSet {
    /// Words the owner forbids.
    pub blocked_keywords: KeywordRule,
    /// Prompt-injection phrases.
    pub jailbreak: JailbreakRule,
    /// Explicit words.
    pub nsfw: NsfwRule,
    /// Personal data.
    pub pii: RedactRule,
    /// API keys and private keys.
    pub secrets: RedactRule,
    /// Allowed topics.
    pub topical_alignment: TopicRule,
    /// Allowed or denied hosts.
    pub url_control: UrlRule,
    /// Most characters allowed; 0 disables the check.
    pub max_chars: u32,
}

/// What a matching rule does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailAction {
    /// End the turn.
    Block,
    /// Replace the match.
    Redact,
}

/// Forbidden words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KeywordRule {
    /// Whether the rule runs.
    pub enabled: bool,
    /// Matched as substrings, ignoring case.
    pub words: Vec<String>,
    /// What a match does.
    pub action: GuardrailAction,
}

impl Default for KeywordRule {
    fn default() -> Self {
        Self {
            enabled: false,
            words: Vec::new(),
            action: GuardrailAction::Block,
        }
    }
}

/// Detection of prompt injection. It always blocks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JailbreakRule {
    /// Whether the rule runs.
    pub enabled: bool,
}

/// Detection of explicit words. It always blocks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NsfwRule {
    /// Whether the rule runs.
    pub enabled: bool,
    /// Additions to the built-in list.
    pub words: Vec<String>,
}

/// Detection of personal data or secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RedactRule {
    /// Whether the rule runs.
    pub enabled: bool,
    /// What a match does.
    pub action: GuardrailAction,
}

impl Default for RedactRule {
    fn default() -> Self {
        Self {
            enabled: false,
            action: GuardrailAction::Redact,
        }
    }
}

/// The topics a message may be about.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TopicRule {
    /// Whether the rule runs.
    pub enabled: bool,
    /// The topics.
    pub topics: Vec<String>,
}

/// Whether listed domains are the only ones allowed, or the ones refused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UrlMode {
    /// Block hosts that are not listed.
    Allow,
    /// Block hosts that are listed.
    #[default]
    Deny,
}

/// Control of the URLs in a text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UrlRule {
    /// Whether the rule runs.
    pub enabled: bool,
    /// How the list is read.
    pub mode: UrlMode,
    /// Lowercase host names; subdomains match too.
    pub domains: Vec<String>,
}

/// Token limits per UTC day and month.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentBudget {
    /// Whether the limits apply.
    pub enabled: bool,
    /// Tokens per day.
    pub daily_tokens: Option<u64>,
    /// Tokens per month.
    pub monthly_tokens: Option<u64>,
    /// The reply when a limit is reached.
    pub block_message: Option<String>,
}

/// A scheduled run of the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentSchedule {
    /// Whether it runs.
    pub enabled: bool,
    /// Five-field cron expression. The server checks its syntax.
    pub cron: String,
    /// The user input of a scheduled turn.
    pub prompt: String,
}

impl Default for AgentSchedule {
    fn default() -> Self {
        Self {
            enabled: false,
            cron: "0 9 * * *".into(),
            prompt: String::new(),
        }
    }
}

/// Where an agent can be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentChannelKind {
    /// Chat page and widget.
    Web,
    /// OpenAI-compatible API.
    Api,
    /// WhatsApp Cloud API.
    WhatsappCloud,
    /// Instagram Messaging.
    Instagram,
    /// WhatsApp Web with QR pairing.
    WhatsappWeb,
}

impl AgentChannelKind {
    /// The JSON and storage name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Api => "api",
            Self::WhatsappCloud => "whatsapp_cloud",
            Self::Instagram => "instagram",
            Self::WhatsappWeb => "whatsapp_web",
        }
    }
}

/// A channel of an agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentChannel {
    /// ID; a new one when missing.
    #[serde(default = "AgentChannelId::new")]
    pub id: AgentChannelId,
    /// Kind.
    pub kind: AgentChannelKind,
    /// Whether it accepts messages.
    pub enabled: bool,
    /// Settings that depend on the kind.
    #[serde(default)]
    pub config: JsonMap,
}

/// What a tool does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentToolKind {
    /// Runs a published workflow.
    Workflow,
}

fn default_parameters() -> JsonMap {
    [
        ("type", json!("object")),
        ("properties", json!({})),
        ("additionalProperties", json!(true)),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}

/// A tool the model may call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTool {
    /// ID; a new one when missing.
    #[serde(default = "AgentToolId::new")]
    pub id: AgentToolId,
    /// Kind.
    pub kind: AgentToolKind,
    /// The name the model uses.
    pub name: String,
    /// What the model is told about it.
    #[serde(default)]
    pub description: String,
    /// The workflow to run.
    pub workflow_id: WorkflowId,
    /// The trigger to start from; `None` picks one.
    #[serde(default)]
    pub trigger_node: Option<String>,
    /// JSON Schema of the arguments.
    #[serde(default = "default_parameters")]
    pub parameters: JsonMap,
    /// Disabled tools are hidden from the model.
    pub enabled: bool,
}

/// A knowledge file with its converted text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentKnowledgeFile {
    /// ID.
    pub id: KnowledgeFileId,
    /// The agent that owns it.
    pub agent_id: AgentId,
    /// Display name.
    pub name: String,
    /// Uploaded file name.
    pub filename: String,
    /// Source format, such as `docx`.
    pub format: String,
    /// The text converted to Markdown.
    pub content: String,
    /// Size of the upload.
    pub size_bytes: u64,
    /// Creation time.
    pub created_at: DateTime<Utc>,
}

impl AgentKnowledgeFile {
    /// The file without its content.
    #[must_use]
    pub fn meta(&self) -> KnowledgeFileMeta {
        KnowledgeFileMeta {
            id: self.id,
            name: self.name.clone(),
            filename: self.filename.clone(),
            format: self.format.clone(),
            size_bytes: self.size_bytes,
            created_at: self.created_at,
        }
    }
}

/// A knowledge file as listed by the API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnowledgeFileMeta {
    /// ID.
    pub id: KnowledgeFileId,
    /// Display name.
    pub name: String,
    /// Uploaded file name.
    pub filename: String,
    /// Source format.
    pub format: String,
    /// Size of the upload.
    pub size_bytes: u64,
    /// Creation time.
    pub created_at: DateTime<Utc>,
}

/// A searchable piece of a knowledge file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentChunk {
    /// ID.
    pub id: AgentChunkId,
    /// The agent that owns it.
    pub agent_id: AgentId,
    /// The file it comes from.
    pub file_id: KnowledgeFileId,
    /// Position in the file, from 0.
    pub idx: u32,
    /// The text.
    pub text: String,
}

/// A conversation with an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSession {
    /// ID.
    pub id: AgentSessionId,
    /// The agent.
    pub agent_id: AgentId,
    /// A channel kind, `test`, or `schedule`.
    pub channel: String,
    /// Identifies the conversation within the channel.
    pub session_key: String,
    /// Display title.
    pub title: String,
    /// The other party, such as a phone number.
    pub external_user: Option<String>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Time of the latest message.
    pub updated_at: DateTime<Utc>,
}

/// A session as listed by the API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionView {
    /// ID.
    pub id: AgentSessionId,
    /// A channel kind, `test`, or `schedule`.
    pub channel: String,
    /// Identifies the conversation within the channel.
    pub session_key: String,
    /// Display title.
    pub title: String,
    /// The other party.
    pub external_user: Option<String>,
    /// Stored messages.
    pub message_count: u64,
    /// Input tokens of all messages.
    pub tokens_in: u64,
    /// Output tokens of all messages.
    pub tokens_out: u64,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Time of the latest message.
    pub updated_at: DateTime<Utc>,
}

/// Who wrote a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    /// The person.
    User,
    /// The model.
    Assistant,
    /// A tool result.
    Tool,
}

impl AgentRole {
    /// The JSON and storage name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }
}

impl FromStr for AgentRole {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        [Self::User, Self::Assistant, Self::Tool]
            .into_iter()
            .find(|role| role.as_str() == text)
            .ok_or(())
    }
}

/// A tool call requested by the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentToolCall {
    /// The provider's call ID.
    pub id: String,
    /// Tool name.
    pub name: String,
    /// Arguments as the model wrote them, normally a JSON object.
    pub arguments: String,
}

/// A stored message of a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentMessage {
    /// ID.
    pub id: AgentMessageId,
    /// The agent.
    pub agent_id: AgentId,
    /// The session.
    pub session_id: AgentSessionId,
    /// Author.
    pub role: AgentRole,
    /// Text.
    pub content: String,
    /// Calls requested by an assistant message.
    #[serde(default)]
    pub tool_calls: Vec<AgentToolCall>,
    /// The call a tool message answers.
    pub tool_call_id: Option<String>,
    /// Tool name of a tool message.
    pub name: Option<String>,
    /// Model that wrote it.
    pub model: Option<String>,
    /// Input tokens.
    pub tokens_in: u64,
    /// Output tokens.
    pub tokens_out: u64,
    /// What went wrong, without secrets.
    pub error: Option<String>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
}

/// A message as returned by the API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageView {
    /// ID.
    pub id: AgentMessageId,
    /// Author.
    pub role: AgentRole,
    /// Text.
    pub content: String,
    /// Calls requested by an assistant message.
    pub tool_calls: Vec<AgentToolCall>,
    /// The call a tool message answers.
    pub tool_call_id: Option<String>,
    /// Tool name of a tool message.
    pub name: Option<String>,
    /// Model that wrote it.
    pub model: Option<String>,
    /// Input tokens.
    pub tokens_in: u64,
    /// Output tokens.
    pub tokens_out: u64,
    /// What went wrong.
    pub error: Option<String>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
}

impl From<AgentMessage> for MessageView {
    fn from(m: AgentMessage) -> Self {
        Self {
            id: m.id,
            role: m.role,
            content: m.content,
            tool_calls: m.tool_calls,
            tool_call_id: m.tool_call_id,
            name: m.name,
            model: m.model,
            tokens_in: m.tokens_in,
            tokens_out: m.tokens_out,
            error: m.error,
            created_at: m.created_at,
        }
    }
}

/// Usage of one window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageBucket {
    /// Input tokens.
    pub tokens_in: u64,
    /// Output tokens.
    pub tokens_out: u64,
    /// Model calls.
    pub requests: u64,
}

/// Usage of the current UTC day and month.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentUsage {
    /// The day.
    pub today: UsageBucket,
    /// The month.
    pub month: UsageBucket,
}

/// A request to run a workflow as a tool.
#[derive(Debug, Clone)]
pub struct AgentWorkflowRequest {
    /// The workflow, whose published version runs.
    pub workflow_id: WorkflowId,
    /// The trigger to start from; `None` picks one as `plan/AGENTS.md` describes.
    pub trigger_node: Option<String>,
    /// The model's arguments, which are untrusted. They become the one input item.
    pub arguments: JsonMap,
    /// Cancelled when the turn no longer wants the result.
    pub cancel: CancellationToken,
}

/// Why a workflow tool gave no result. The text is short and free of secrets.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct AgentWorkflowError {
    /// Shown to the model.
    pub message: String,
}

/// Runs published workflows for agent tools.
#[async_trait]
pub trait AgentWorkflowRunner: Send + Sync {
    /// Runs the workflow and returns its last output items.
    async fn run_workflow(
        &self,
        request: AgentWorkflowRequest,
    ) -> Result<Vec<Item>, AgentWorkflowError>;
}

/// Reads an update from JSON, reporting unknown fields and wrong types with their path.
///
/// # Errors
///
/// Returns one issue for the first value that does not fit. Ranges and uniqueness are
/// checked by [`validate_agent`].
pub fn parse_agent_update(value: Value) -> Result<AgentUpdate, Vec<Issue>> {
    serde_path_to_error::deserialize(value).map_err(|error| {
        let path = error.path().to_string();
        vec![issue(
            if path == "." { String::new() } else { path },
            error.into_inner().to_string(),
        )]
    })
}

fn issue(path: impl Into<String>, message: impl Into<String>) -> Issue {
    Issue {
        path: path.into(),
        node_id: None,
        message: message.into(),
    }
}

#[derive(Default)]
struct Issues(Vec<Issue>);

impl Issues {
    fn add(&mut self, path: impl Into<String>, message: impl fmt::Display) {
        self.0.push(issue(path, message.to_string()));
    }

    fn length(&mut self, path: impl Into<String>, text: &str, min: usize, max: usize) {
        let length = text.chars().count();
        if length < min || length > max {
            if min == 0 {
                self.add(path, format_args!("Use at most {max} characters."));
            } else {
                self.add(path, format_args!("Use {min} to {max} characters."));
            }
        }
    }

    fn entries(&mut self, path: &str, entries: &[String], max: usize, max_chars: usize) {
        if entries.len() > max {
            self.add(path, format_args!("Use at most {max} entries."));
        }
        for (i, entry) in entries.iter().enumerate() {
            if entry.trim().is_empty() || entry.chars().count() > max_chars {
                self.add(
                    format!("{path}[{i}]"),
                    format_args!("Use 1 to {max_chars} characters."),
                );
            }
        }
    }
}

fn valid_name(text: &str, first: fn(u8) -> bool, rest: fn(u8) -> bool) -> bool {
    let bytes = text.as_bytes();
    bytes.len() <= 64 && bytes.first().is_some_and(|b| first(*b)) && bytes.iter().all(|b| rest(*b))
}

fn lower_or_digit(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}

fn valid_host(domain: &str) -> bool {
    domain.len() <= 253
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .chars()
                    .all(|c| c == '-' || c == '_' || (c.is_alphanumeric() && !c.is_uppercase()))
        })
}

/// Whether the text is an `http` or `https` origin, as the chat trigger reads it.
fn valid_origin(text: &str) -> bool {
    !text.chars().any(char::is_control)
        && reqwest::Url::parse(text).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none()
        })
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct WebConfig {
    // Only their type is checked.
    #[serde(rename = "title")]
    _title: String,
    #[serde(rename = "welcome_message")]
    _welcome_message: String,
    access: WebAccess,
    password_credential: Option<String>,
    allowed_origins: String,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            _title: String::new(),
            _welcome_message: String::new(),
            access: WebAccess::Public,
            password_credential: None,
            allowed_origins: String::new(),
        }
    }
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum WebAccess {
    Public,
    Password,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetaConfig {
    #[serde(default)]
    credential_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyConfig {}

fn typed_config<T: serde::de::DeserializeOwned>(
    issues: &mut Issues,
    path: &str,
    config: &JsonMap,
) -> Option<T> {
    match serde_path_to_error::deserialize(Value::Object(config.clone())) {
        Ok(typed) => Some(typed),
        Err(error) => {
            let inner = error.path().to_string();
            let path = if inner == "." {
                path.to_owned()
            } else {
                format!("{path}.{inner}")
            };
            issues.add(path, error.into_inner());
            None
        }
    }
}

fn require_credential(issues: &mut Issues, path: String, id: Option<&str>) {
    if id.and_then(|id| id.parse::<CredentialId>().ok()).is_none() {
        issues.add(path, "Choose a credential.");
    }
}

fn validate_channel(issues: &mut Issues, path: &str, channel: &AgentChannel) {
    let config = &channel.config;
    match channel.kind {
        AgentChannelKind::Web => {
            let Some(web) = typed_config::<WebConfig>(issues, path, config) else {
                return;
            };
            if web.access == WebAccess::Password {
                require_credential(
                    issues,
                    format!("{path}.password_credential"),
                    web.password_credential.as_deref(),
                );
            } else if web
                .password_credential
                .is_some_and(|id| !id.is_empty() && id.parse::<CredentialId>().is_err())
            {
                issues.add(
                    format!("{path}.password_credential"),
                    "Use a credential ID.",
                );
            }
            let invalid = web
                .allowed_origins
                .split(',')
                .map(str::trim)
                .any(|origin| !origin.is_empty() && !valid_origin(origin));
            if invalid {
                issues.add(
                    format!("{path}.allowed_origins"),
                    "Use origins such as https://example.com, separated by commas.",
                );
            }
        }
        AgentChannelKind::WhatsappCloud | AgentChannelKind::Instagram => {
            if let Some(meta) = typed_config::<MetaConfig>(issues, path, config) {
                require_credential(
                    issues,
                    format!("{path}.credential_id"),
                    meta.credential_id.as_deref(),
                );
            }
        }
        AgentChannelKind::Api | AgentChannelKind::WhatsappWeb => {
            typed_config::<EmptyConfig>(issues, path, config);
        }
    }
}

fn validate_guardrails(issues: &mut Issues, path: &str, set: &GuardrailSet) {
    issues.entries(
        &format!("{path}.blocked_keywords.words"),
        &set.blocked_keywords.words,
        100,
        200,
    );
    issues.entries(&format!("{path}.nsfw.words"), &set.nsfw.words, 100, 200);
    issues.entries(
        &format!("{path}.topical_alignment.topics"),
        &set.topical_alignment.topics,
        20,
        200,
    );
    let domains = &set.url_control.domains;
    if domains.len() > 100 {
        issues.add(
            format!("{path}.url_control.domains"),
            "Use at most 100 entries.",
        );
    }
    for (i, domain) in domains.iter().enumerate() {
        if !valid_host(domain) {
            issues.add(
                format!("{path}.url_control.domains[{i}]"),
                "Use a lowercase host name such as example.com.",
            );
        }
    }
    if set.max_chars > 50_000 {
        issues.add(format!("{path}.max_chars"), "Use 0 to 50000.");
    }
}

/// Checks every range, format, and uniqueness rule and returns all problems at once.
///
/// The server additionally checks that referenced records exist and have the right type,
/// and the cron syntax.
#[must_use]
pub fn validate_agent(agent: &AgentUpdate) -> Vec<Issue> {
    let mut issues = Issues::default();

    issues.length("name", agent.name.trim(), 1, 120);
    if !valid_name(&agent.slug, lower_or_digit, |b| {
        lower_or_digit(b) || b == b'-'
    }) {
        issues.add(
            "slug",
            "Use up to 64 lowercase letters, digits, and hyphens, not starting with a hyphen.",
        );
    }
    issues.length("description", &agent.description, 0, 2_000);
    issues.length("instructions", &agent.instructions, 0, 50_000);

    let model = &agent.model;
    if let Some(primary) = &model.primary {
        issues.length("model.primary.model", &primary.model, 1, 200);
    }
    if model.fallbacks.len() > 5 {
        issues.add("model.fallbacks", "Use at most 5 fallbacks.");
    }
    for (i, choice) in model.fallbacks.iter().enumerate() {
        issues.length(format!("model.fallbacks[{i}].model"), &choice.model, 1, 200);
    }
    if !(0.0..=2.0).contains(&model.temperature) {
        issues.add("model.temperature", "Use 0 to 2.");
    }
    if model
        .max_output_tokens
        .is_some_and(|n| !(1..=200_000).contains(&n))
    {
        issues.add(
            "model.max_output_tokens",
            "Use 1 to 200000, or leave it empty.",
        );
    }

    if agent.memory.limit > 200 {
        issues.add("memory.limit", "Use 0 to 200.");
    }

    let search = &agent.web_search;
    if search.enabled && search.credential_id.is_none() {
        issues.add("web_search.credential_id", "Choose a credential.");
    }
    if !(1..=10).contains(&search.max_results) {
        issues.add("web_search.max_results", "Use 1 to 10.");
    }

    let guardrails = &agent.guardrails;
    issues.length(
        "guardrails.block_message",
        &guardrails.block_message,
        0,
        500,
    );
    validate_guardrails(&mut issues, "guardrails.input", &guardrails.input);
    validate_guardrails(&mut issues, "guardrails.output", &guardrails.output);

    let budget = &agent.budget;
    for (path, limit) in [
        ("budget.daily_tokens", budget.daily_tokens),
        ("budget.monthly_tokens", budget.monthly_tokens),
    ] {
        if limit.is_some_and(|n| n == 0 || n > i64::MAX as u64) {
            issues.add(path, "Use a positive number, or leave it empty.");
        }
    }
    if let Some(message) = &budget.block_message {
        issues.length("budget.block_message", message, 0, 500);
    }

    let schedule = &agent.schedule;
    let min = usize::from(schedule.enabled);
    issues.length("schedule.prompt", &schedule.prompt, min, 4_000);

    let mut kinds = HashSet::new();
    let mut channel_ids = HashSet::new();
    for (i, channel) in agent.channels.iter().enumerate() {
        if !channel_ids.insert(channel.id) {
            issues.add(format!("channels[{i}].id"), "This ID is used twice.");
        }
        if !kinds.insert(channel.kind) {
            issues.add(format!("channels[{i}].kind"), "Use each channel kind once.");
        }
        validate_channel(&mut issues, &format!("channels[{i}].config"), channel);
    }

    let mut names = HashSet::new();
    let mut tool_ids = HashSet::new();
    for (i, tool) in agent.tools.iter().enumerate() {
        if !tool_ids.insert(tool.id) {
            issues.add(format!("tools[{i}].id"), "This ID is used twice.");
        }
        if !valid_name(
            &tool.name,
            |b| b.is_ascii_lowercase(),
            |b| lower_or_digit(b) || b == b'_' || b == b'-',
        ) {
            issues.add(
                format!("tools[{i}].name"),
                "Use up to 64 lowercase letters, digits, _ and -, starting with a letter.",
            );
        }
        if !names.insert(tool.name.to_ascii_lowercase()) {
            issues.add(format!("tools[{i}].name"), "This name is used twice.");
        }
        if tool.trigger_node.as_deref() == Some("") {
            issues.add(
                format!("tools[{i}].trigger_node"),
                "Choose a trigger, or leave it empty.",
            );
        }
        if tool.parameters.get("type").and_then(Value::as_str) != Some("object") {
            issues.add(
                format!("tools[{i}].parameters"),
                "Use a JSON Schema with type \"object\".",
            );
        }
    }

    issues.0
}
