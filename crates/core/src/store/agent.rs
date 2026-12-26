//! Storage contracts for agents. The guarantees of the [parent module](super) hold here.
//!
//! Token counts of one message or one usage addition are capped at [`MAX_TOKENS`].

use std::collections::HashSet;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use super::StoreError;
use crate::{
    Agent, AgentChannel, AgentChannelId, AgentChunk, AgentId, AgentKnowledgeFile, AgentMessage,
    AgentMessageId, AgentSession, AgentSessionId, AgentTool, AgentToolId, AgentUpdate, AgentUsage,
    KnowledgeFileId, KnowledgeFileMeta, SessionView, UsageBucket,
};

/// Most tokens or requests counted by one write; larger values are stored as this.
pub const MAX_TOKENS: u64 = u32::MAX as u64;

/// Refuses channels and tools that repeat an ID, a channel kind, or a tool name.
///
/// # Errors
///
/// Returns [`StoreError::AlreadyExists`].
pub fn check_agent_parts(channels: &[AgentChannel], tools: &[AgentTool]) -> Result<(), StoreError> {
    let (mut ids, mut kinds) = (HashSet::new(), HashSet::new());
    for channel in channels {
        if !ids.insert(channel.id) {
            return Err(StoreError::AlreadyExists("channel"));
        }
        if !kinds.insert(channel.kind) {
            return Err(StoreError::AlreadyExists("channel of this kind"));
        }
    }
    let (mut ids, mut names) = (HashSet::new(), HashSet::new());
    for tool in tools {
        if !ids.insert(tool.id) {
            return Err(StoreError::AlreadyExists("tool"));
        }
        if !names.insert(tool.name.to_ascii_uppercase()) {
            return Err(StoreError::AlreadyExists("tool with this name"));
        }
    }
    Ok(())
}

/// The distinct words of a search text: runs of letters and digits, in lowercase.
#[must_use]
pub fn search_tokens(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .filter(|word| seen.insert(word.clone()))
        .collect()
}

/// A chunk found by a search, with the file it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkHit {
    /// The chunk.
    pub chunk: AgentChunk,
    /// Its file.
    pub file: KnowledgeFileMeta,
}

/// Which sessions of an agent to list.
#[derive(Debug, Clone, Default)]
pub struct SessionFilter {
    /// Only this channel.
    pub channel: Option<String>,
    /// Rows to skip.
    pub offset: u64,
    /// Most rows to return.
    pub limit: u32,
}

/// One page of sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPage {
    /// The rows.
    pub sessions: Vec<SessionView>,
    /// Matching rows on all pages.
    pub total: u64,
}

/// Agents, their channels and tools, channel events, and schedule state.
///
/// Changing a channel or tool is a change of the agent: it adds 1 to the revision.
#[async_trait]
pub trait AgentStore: Send + Sync {
    /// Stores a new agent at revision 1.
    ///
    /// # Errors
    ///
    /// [`StoreError::AlreadyExists`] if the ID, slug, or a channel or tool is taken.
    async fn create_agent(&self, agent: Agent) -> Result<Agent, StoreError>;

    /// Reads one agent.
    async fn get_agent(&self, id: AgentId) -> Result<Option<Agent>, StoreError>;

    /// Reads the agent with this slug.
    async fn find_agent_by_slug(&self, slug: &str) -> Result<Option<Agent>, StoreError>;

    /// Every agent, oldest ID first.
    async fn list_agents(&self) -> Result<Vec<Agent>, StoreError>;

    /// Replaces the editable fields, channels, and tools.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`], [`StoreError::RevisionConflict`] when `update.revision`
    /// is not the stored one, or [`StoreError::AlreadyExists`] as for creation.
    async fn update_agent(
        &self,
        id: AgentId,
        update: AgentUpdate,
        now: DateTime<Utc>,
    ) -> Result<Agent, StoreError>;

    /// Deletes the agent and everything that belongs to it.
    async fn delete_agent(&self, id: AgentId) -> Result<(), StoreError>;

    /// Reads a channel and the agent it belongs to.
    async fn get_agent_channel(
        &self,
        id: AgentChannelId,
    ) -> Result<Option<(AgentId, AgentChannel)>, StoreError>;

    /// Adds the channel, or replaces the one with its ID.
    async fn put_agent_channel(
        &self,
        agent_id: AgentId,
        channel: AgentChannel,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError>;

    /// Deletes a channel of the agent.
    async fn delete_agent_channel(
        &self,
        agent_id: AgentId,
        id: AgentChannelId,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError>;

    /// Adds the tool, or replaces the one with its ID.
    async fn put_agent_tool(
        &self,
        agent_id: AgentId,
        tool: AgentTool,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError>;

    /// Deletes a tool of the agent.
    async fn delete_agent_tool(
        &self,
        agent_id: AgentId,
        id: AgentToolId,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError>;

    /// Records a provider's event ID. Returns `false` if it was recorded before.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] if the channel does not exist.
    async fn record_channel_event(
        &self,
        channel_id: AgentChannelId,
        external_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, StoreError>;

    /// Forgets events recorded before `before` and returns how many.
    async fn prune_channel_events(&self, before: DateTime<Utc>) -> Result<u64, StoreError>;

    /// When the agent's schedule last fired.
    async fn schedule_last_fired(
        &self,
        agent_id: AgentId,
    ) -> Result<Option<DateTime<Utc>>, StoreError>;

    /// Saves when the agent's schedule last fired.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] if the agent does not exist.
    async fn set_schedule_last_fired(
        &self,
        agent_id: AgentId,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError>;
}

/// Knowledge files and their searchable chunks.
#[async_trait]
pub trait AgentKnowledgeStore: Send + Sync {
    /// Stores a file together with its chunks.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] without the agent, [`StoreError::Conflict`] if a chunk
    /// names another agent or file, or [`StoreError::AlreadyExists`] for a taken ID.
    async fn add_knowledge_file(
        &self,
        file: AgentKnowledgeFile,
        chunks: Vec<AgentChunk>,
    ) -> Result<(), StoreError>;

    /// Reads a file of the agent with its content.
    async fn get_knowledge_file(
        &self,
        agent_id: AgentId,
        id: KnowledgeFileId,
    ) -> Result<Option<AgentKnowledgeFile>, StoreError>;

    /// The agent's files, oldest first.
    async fn list_knowledge_files(
        &self,
        agent_id: AgentId,
    ) -> Result<Vec<KnowledgeFileMeta>, StoreError>;

    /// Deletes a file, its chunks, and their search entries.
    async fn delete_knowledge_file(
        &self,
        agent_id: AgentId,
        id: KnowledgeFileId,
    ) -> Result<(), StoreError>;

    /// The agent's chunks that contain any word of `query` (see [`search_tokens`]), best
    /// first, then by position in the file. A query without words finds nothing.
    async fn search_chunks(
        &self,
        agent_id: AgentId,
        query: &str,
        limit: u32,
    ) -> Result<Vec<ChunkHit>, StoreError>;
}

/// Chat sessions and their messages.
#[async_trait]
pub trait AgentSessionStore: Send + Sync {
    /// Returns the session with this agent, channel, and key, storing `session` if there
    /// is none. An existing session is not changed.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] if the agent does not exist.
    async fn find_or_create_agent_session(
        &self,
        session: AgentSession,
    ) -> Result<AgentSession, StoreError>;

    /// Reads a session of the agent.
    async fn get_agent_session(
        &self,
        agent_id: AgentId,
        id: AgentSessionId,
    ) -> Result<Option<AgentSession>, StoreError>;

    /// A page of sessions by `updated_at`, newest first, then by ID, newest first, with
    /// the number of sessions that match the filter's channel.
    async fn list_agent_sessions(
        &self,
        agent_id: AgentId,
        filter: &SessionFilter,
    ) -> Result<SessionPage, StoreError>;

    /// The messages of a session by `created_at`, then insertion order. With `last`, only
    /// that many of the newest, in the same order.
    async fn list_agent_messages(
        &self,
        agent_id: AgentId,
        session_id: AgentSessionId,
        last: Option<u32>,
    ) -> Result<Vec<AgentMessage>, StoreError>;

    /// Deletes a session and its messages.
    async fn delete_agent_session(
        &self,
        agent_id: AgentId,
        id: AgentSessionId,
    ) -> Result<(), StoreError>;

    /// Stores a message and moves the session's `updated_at` forward to its time.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] if the agent has no such session, or
    /// [`StoreError::AlreadyExists`] for a taken ID.
    async fn append_agent_message(&self, message: AgentMessage) -> Result<(), StoreError>;

    /// Sets the error text of a stored message.
    async fn set_agent_message_error(
        &self,
        id: AgentMessageId,
        error: &str,
    ) -> Result<(), StoreError>;
}

/// Token usage per agent and UTC day.
#[async_trait]
pub trait AgentUsageStore: Send + Sync {
    /// Adds to the counts of a day.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] if the agent does not exist.
    async fn add_usage(
        &self,
        agent_id: AgentId,
        day: NaiveDate,
        usage: UsageBucket,
    ) -> Result<(), StoreError>;

    /// Totals of the day `today` and of its calendar month.
    async fn agent_usage(
        &self,
        agent_id: AgentId,
        today: NaiveDate,
    ) -> Result<AgentUsage, StoreError>;
}
