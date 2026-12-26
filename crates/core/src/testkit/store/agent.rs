//! The in-memory agent stores.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashSet},
};

use async_trait::async_trait;
use chrono::{DateTime, Datelike, NaiveDate, Utc};

use super::{MemoryStore, ms, take};
use crate::{
    Agent, AgentChannel, AgentChannelId, AgentChunk, AgentChunkId, AgentId, AgentKnowledgeFile,
    AgentMessage, AgentMessageId, AgentSession, AgentSessionId, AgentTool, AgentToolId,
    AgentUpdate, AgentUsage, KnowledgeFileId, KnowledgeFileMeta, SessionView, UsageBucket,
    store::*,
};

#[derive(Debug, Default)]
pub(super) struct AgentData {
    agents: BTreeMap<AgentId, Agent>,
    files: BTreeMap<KnowledgeFileId, AgentKnowledgeFile>,
    chunks: Vec<AgentChunk>,
    sessions: BTreeMap<AgentSessionId, AgentSession>,
    /// In insertion order.
    messages: Vec<AgentMessage>,
    usage: BTreeMap<(AgentId, NaiveDate), UsageBucket>,
    events: BTreeMap<(AgentChannelId, String), DateTime<Utc>>,
    fired: BTreeMap<AgentId, DateTime<Utc>>,
}

impl AgentData {
    fn agent(&mut self, id: AgentId) -> Result<&mut Agent, StoreError> {
        self.agents
            .get_mut(&id)
            .ok_or_else(|| StoreError::not_found("agent", id))
    }

    /// Checks the constraints that span agents.
    fn check_unique(&self, agent: &Agent) -> Result<(), StoreError> {
        check_agent_parts(&agent.channels, &agent.tools)?;
        for other in self.agents.values().filter(|other| other.id != agent.id) {
            if other.slug == agent.slug {
                return Err(StoreError::AlreadyExists("agent with this slug"));
            }
            if other
                .channels
                .iter()
                .any(|c| agent.channels.iter().any(|new| new.id == c.id))
            {
                return Err(StoreError::AlreadyExists("channel"));
            }
            if other
                .tools
                .iter()
                .any(|t| agent.tools.iter().any(|new| new.id == t.id))
            {
                return Err(StoreError::AlreadyExists("tool"));
            }
        }
        Ok(())
    }

    /// Stores a changed agent as its next revision.
    fn save(&mut self, mut agent: Agent, now: DateTime<Utc>) -> Result<Agent, StoreError> {
        self.check_unique(&agent)?;
        agent.revision += 1;
        agent.updated_at = ms(now);
        // Events of removed channels go with them.
        if let Some(old) = self.agents.get(&agent.id) {
            let removed: HashSet<_> = old
                .channels
                .iter()
                .map(|c| c.id)
                .filter(|id| agent.channels.iter().all(|c| c.id != *id))
                .collect();
            self.events.retain(|(id, _), _| !removed.contains(id));
        }
        self.agents.insert(agent.id, agent.clone());
        Ok(agent)
    }

    fn session(&self, agent_id: AgentId, id: AgentSessionId) -> Result<&AgentSession, StoreError> {
        self.sessions
            .get(&id)
            .filter(|s| s.agent_id == agent_id)
            .ok_or_else(|| StoreError::not_found("session", id))
    }
}

#[async_trait]
impl AgentStore for MemoryStore {
    async fn create_agent(&self, mut agent: Agent) -> Result<Agent, StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        if data.agents.contains_key(&agent.id) {
            return Err(StoreError::AlreadyExists("agent"));
        }
        data.check_unique(&agent)?;
        agent.revision = 1;
        agent.created_at = ms(agent.created_at);
        agent.updated_at = ms(agent.updated_at);
        data.agents.insert(agent.id, agent.clone());
        Ok(agent)
    }

    async fn get_agent(&self, id: AgentId) -> Result<Option<Agent>, StoreError> {
        Ok(self.lock().agent.agents.get(&id).cloned())
    }

    async fn find_agent_by_slug(&self, slug: &str) -> Result<Option<Agent>, StoreError> {
        let data = self.lock();
        Ok(data.agent.agents.values().find(|a| a.slug == slug).cloned())
    }

    async fn list_agents(&self) -> Result<Vec<Agent>, StoreError> {
        Ok(self.lock().agent.agents.values().cloned().collect())
    }

    async fn update_agent(
        &self,
        id: AgentId,
        update: AgentUpdate,
        now: DateTime<Utc>,
    ) -> Result<Agent, StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        let old = data.agent(id)?;
        if old.revision != update.revision {
            return Err(StoreError::RevisionConflict {
                current: old.revision,
            });
        }
        let agent = Agent {
            id,
            name: update.name,
            slug: update.slug,
            description: update.description,
            instructions: update.instructions,
            model: update.model,
            memory: update.memory,
            web_search: update.web_search,
            guardrails: update.guardrails,
            budget: update.budget,
            schedule: update.schedule,
            channels: update.channels,
            tools: update.tools,
            revision: old.revision,
            created_at: old.created_at,
            updated_at: old.updated_at,
        };
        data.save(agent, now)
    }

    async fn delete_agent(&self, id: AgentId) -> Result<(), StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        let agent = data
            .agents
            .remove(&id)
            .ok_or_else(|| StoreError::not_found("agent", id))?;
        data.events
            .retain(|(channel, _), _| agent.channels.iter().all(|c| c.id != *channel));
        data.files.retain(|_, f| f.agent_id != id);
        data.chunks.retain(|c| c.agent_id != id);
        data.sessions.retain(|_, s| s.agent_id != id);
        data.messages.retain(|m| m.agent_id != id);
        data.usage.retain(|(agent, _), _| *agent != id);
        data.fired.remove(&id);
        Ok(())
    }

    async fn get_agent_channel(
        &self,
        id: AgentChannelId,
    ) -> Result<Option<(AgentId, AgentChannel)>, StoreError> {
        let data = self.lock();
        Ok(data.agent.agents.values().find_map(|agent| {
            let channel = agent.channels.iter().find(|c| c.id == id)?;
            Some((agent.id, channel.clone()))
        }))
    }

    async fn put_agent_channel(
        &self,
        agent_id: AgentId,
        channel: AgentChannel,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        let mut agent = data.agent(agent_id)?.clone();
        match agent.channels.iter_mut().find(|c| c.id == channel.id) {
            Some(old) => *old = channel,
            None => agent.channels.push(channel),
        }
        data.save(agent, now).map(drop)
    }

    async fn delete_agent_channel(
        &self,
        agent_id: AgentId,
        id: AgentChannelId,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        let mut agent = data.agent(agent_id)?.clone();
        let before = agent.channels.len();
        agent.channels.retain(|c| c.id != id);
        if agent.channels.len() == before {
            return Err(StoreError::not_found("channel", id));
        }
        data.save(agent, now).map(drop)
    }

    async fn put_agent_tool(
        &self,
        agent_id: AgentId,
        tool: AgentTool,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        let mut agent = data.agent(agent_id)?.clone();
        match agent.tools.iter_mut().find(|t| t.id == tool.id) {
            Some(old) => *old = tool,
            None => agent.tools.push(tool),
        }
        data.save(agent, now).map(drop)
    }

    async fn delete_agent_tool(
        &self,
        agent_id: AgentId,
        id: AgentToolId,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        let mut agent = data.agent(agent_id)?.clone();
        let before = agent.tools.len();
        agent.tools.retain(|t| t.id != id);
        if agent.tools.len() == before {
            return Err(StoreError::not_found("tool", id));
        }
        data.save(agent, now).map(drop)
    }

    async fn record_channel_event(
        &self,
        channel_id: AgentChannelId,
        external_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        let known = data
            .agents
            .values()
            .any(|a| a.channels.iter().any(|c| c.id == channel_id));
        if !known {
            return Err(StoreError::not_found("channel", channel_id));
        }
        let key = (channel_id, external_id.to_owned());
        if data.events.contains_key(&key) {
            return Ok(false);
        }
        data.events.insert(key, ms(now));
        Ok(true)
    }

    async fn prune_channel_events(&self, before: DateTime<Utc>) -> Result<u64, StoreError> {
        let mut data = self.lock();
        let events = &mut data.agent.events;
        let count = events.len();
        events.retain(|_, at| *at >= ms(before));
        Ok((count - events.len()) as u64)
    }

    async fn schedule_last_fired(
        &self,
        agent_id: AgentId,
    ) -> Result<Option<DateTime<Utc>>, StoreError> {
        Ok(self.lock().agent.fired.get(&agent_id).copied())
    }

    async fn set_schedule_last_fired(
        &self,
        agent_id: AgentId,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        data.agent.agent(agent_id)?;
        data.agent.fired.insert(agent_id, ms(at));
        Ok(())
    }
}

#[async_trait]
impl AgentKnowledgeStore for MemoryStore {
    async fn add_knowledge_file(
        &self,
        mut file: AgentKnowledgeFile,
        chunks: Vec<AgentChunk>,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        data.agent(file.agent_id)?;
        if chunks
            .iter()
            .any(|c| c.agent_id != file.agent_id || c.file_id != file.id)
        {
            return Err(StoreError::Conflict("a chunk belongs to another file"));
        }
        if data.files.contains_key(&file.id) {
            return Err(StoreError::AlreadyExists("knowledge file"));
        }
        let mut ids: HashSet<AgentChunkId> = data.chunks.iter().map(|c| c.id).collect();
        if !chunks.iter().all(|c| ids.insert(c.id)) {
            return Err(StoreError::AlreadyExists("knowledge chunk"));
        }
        file.created_at = ms(file.created_at);
        data.files.insert(file.id, file);
        data.chunks.extend(chunks);
        Ok(())
    }

    async fn get_knowledge_file(
        &self,
        agent_id: AgentId,
        id: KnowledgeFileId,
    ) -> Result<Option<AgentKnowledgeFile>, StoreError> {
        let data = self.lock();
        let file = data.agent.files.get(&id);
        Ok(file.filter(|f| f.agent_id == agent_id).cloned())
    }

    async fn list_knowledge_files(
        &self,
        agent_id: AgentId,
    ) -> Result<Vec<KnowledgeFileMeta>, StoreError> {
        let data = self.lock();
        let mut files: Vec<_> = data
            .agent
            .files
            .values()
            .filter(|f| f.agent_id == agent_id)
            .map(AgentKnowledgeFile::meta)
            .collect();
        files.sort_by_key(|f| (f.created_at, f.id));
        Ok(files)
    }

    async fn delete_knowledge_file(
        &self,
        agent_id: AgentId,
        id: KnowledgeFileId,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        if data.files.get(&id).is_none_or(|f| f.agent_id != agent_id) {
            return Err(StoreError::not_found("knowledge file", id));
        }
        data.files.remove(&id);
        data.chunks.retain(|c| c.file_id != id);
        Ok(())
    }

    /// Ranks by distinct words found, then by how often they occur for the chunk's
    /// length. This approximates the BM25 order of SQLite for clear cases only.
    async fn search_chunks(
        &self,
        agent_id: AgentId,
        query: &str,
        limit: u32,
    ) -> Result<Vec<ChunkHit>, StoreError> {
        let tokens = search_tokens(query);
        let data = self.lock();
        let mut hits: Vec<(usize, f64, &AgentChunk)> = data
            .agent
            .chunks
            .iter()
            .filter(|c| c.agent_id == agent_id)
            .filter_map(|chunk| {
                let lower = chunk.text.to_lowercase();
                let words: Vec<&str> = lower
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|w| !w.is_empty())
                    .collect();
                let found: Vec<usize> = tokens
                    .iter()
                    .map(|t| words.iter().filter(|w| *w == t).count())
                    .filter(|n| *n > 0)
                    .collect();
                let density = found.iter().sum::<usize>() as f64 / words.len().max(1) as f64;
                (!found.is_empty()).then_some((found.len(), density, chunk))
            })
            .collect();
        hits.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(b.1.total_cmp(&a.1))
                .then((a.2.idx, a.2.file_id).cmp(&(b.2.idx, b.2.file_id)))
        });
        Ok(take(
            hits.into_iter().filter_map(|(_, _, chunk)| {
                let file = data.agent.files.get(&chunk.file_id)?.meta();
                Some(ChunkHit {
                    chunk: chunk.clone(),
                    file,
                })
            }),
            limit,
        ))
    }
}

#[async_trait]
impl AgentSessionStore for MemoryStore {
    async fn find_or_create_agent_session(
        &self,
        mut session: AgentSession,
    ) -> Result<AgentSession, StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        data.agent(session.agent_id)?;
        if let Some(found) = data.sessions.values().find(|s| {
            s.agent_id == session.agent_id
                && s.channel == session.channel
                && s.session_key == session.session_key
        }) {
            return Ok(found.clone());
        }
        if data.sessions.contains_key(&session.id) {
            return Err(StoreError::AlreadyExists("session"));
        }
        session.created_at = ms(session.created_at);
        session.updated_at = ms(session.updated_at);
        data.sessions.insert(session.id, session.clone());
        Ok(session)
    }

    async fn get_agent_session(
        &self,
        agent_id: AgentId,
        id: AgentSessionId,
    ) -> Result<Option<AgentSession>, StoreError> {
        Ok(self.lock().agent.session(agent_id, id).ok().cloned())
    }

    async fn list_agent_sessions(
        &self,
        agent_id: AgentId,
        filter: &SessionFilter,
    ) -> Result<SessionPage, StoreError> {
        let data = self.lock();
        let mut sessions: Vec<&AgentSession> = data
            .agent
            .sessions
            .values()
            .filter(|s| s.agent_id == agent_id)
            .filter(|s| filter.channel.as_ref().is_none_or(|c| *c == s.channel))
            .collect();
        sessions.sort_by_key(|s| Reverse((s.updated_at, s.id)));
        let total = sessions.len() as u64;
        let offset = usize::try_from(filter.offset).unwrap_or(usize::MAX);
        let views = sessions.into_iter().skip(offset).map(|s| {
            let mut view = SessionView {
                id: s.id,
                channel: s.channel.clone(),
                session_key: s.session_key.clone(),
                title: s.title.clone(),
                external_user: s.external_user.clone(),
                message_count: 0,
                tokens_in: 0,
                tokens_out: 0,
                created_at: s.created_at,
                updated_at: s.updated_at,
            };
            for m in data.agent.messages.iter().filter(|m| m.session_id == s.id) {
                view.message_count += 1;
                view.tokens_in += m.tokens_in;
                view.tokens_out += m.tokens_out;
            }
            view
        });
        Ok(SessionPage {
            sessions: take(views, filter.limit),
            total,
        })
    }

    async fn list_agent_messages(
        &self,
        agent_id: AgentId,
        session_id: AgentSessionId,
        last: Option<u32>,
    ) -> Result<Vec<AgentMessage>, StoreError> {
        let data = self.lock();
        let mut messages: Vec<_> = data
            .agent
            .messages
            .iter()
            .filter(|m| m.agent_id == agent_id && m.session_id == session_id)
            .cloned()
            .collect();
        messages.sort_by_key(|m| m.created_at); // Stable: keeps insertion order.
        if let Some(last) = last {
            messages.drain(..messages.len().saturating_sub(last as usize));
        }
        Ok(messages)
    }

    async fn delete_agent_session(
        &self,
        agent_id: AgentId,
        id: AgentSessionId,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        data.session(agent_id, id)?;
        data.sessions.remove(&id);
        data.messages.retain(|m| m.session_id != id);
        Ok(())
    }

    async fn append_agent_message(&self, mut message: AgentMessage) -> Result<(), StoreError> {
        let mut data = self.lock();
        let data = &mut data.agent;
        data.session(message.agent_id, message.session_id)?;
        if data.messages.iter().any(|m| m.id == message.id) {
            return Err(StoreError::AlreadyExists("message"));
        }
        message.created_at = ms(message.created_at);
        message.tokens_in = message.tokens_in.min(MAX_TOKENS);
        message.tokens_out = message.tokens_out.min(MAX_TOKENS);
        if let Some(session) = data.sessions.get_mut(&message.session_id) {
            session.updated_at = session.updated_at.max(message.created_at);
        }
        data.messages.push(message);
        Ok(())
    }

    async fn set_agent_message_error(
        &self,
        id: AgentMessageId,
        error: &str,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        let message = data
            .agent
            .messages
            .iter_mut()
            .find(|m| m.id == id)
            .ok_or_else(|| StoreError::not_found("message", id))?;
        message.error = Some(error.to_owned());
        Ok(())
    }
}

#[async_trait]
impl AgentUsageStore for MemoryStore {
    async fn add_usage(
        &self,
        agent_id: AgentId,
        day: NaiveDate,
        usage: UsageBucket,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        data.agent.agent(agent_id)?;
        let total = data.agent.usage.entry((agent_id, day)).or_default();
        total.tokens_in += usage.tokens_in.min(MAX_TOKENS);
        total.tokens_out += usage.tokens_out.min(MAX_TOKENS);
        total.requests += usage.requests.min(MAX_TOKENS);
        Ok(())
    }

    async fn agent_usage(
        &self,
        agent_id: AgentId,
        today: NaiveDate,
    ) -> Result<AgentUsage, StoreError> {
        let data = self.lock();
        let mut usage = AgentUsage::default();
        for ((agent, day), bucket) in &data.agent.usage {
            if *agent != agent_id || (day.year(), day.month()) != (today.year(), today.month()) {
                continue;
            }
            usage.month.tokens_in += bucket.tokens_in;
            usage.month.tokens_out += bucket.tokens_out;
            usage.month.requests += bucket.requests;
            if *day == today {
                usage.today = *bucket;
            }
        }
        Ok(usage)
    }
}
