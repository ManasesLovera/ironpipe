//! The agent stores for SQLite.

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use ironpipe_core::store::{
    AgentKnowledgeStore, AgentSessionStore, AgentStore, AgentUsageStore, ChunkHit, MAX_TOKENS,
    SessionFilter, SessionPage, StoreError, check_agent_parts, search_tokens,
};
use ironpipe_core::{
    Agent, AgentChannel, AgentChannelId, AgentChannelKind, AgentChunk, AgentId, AgentKnowledgeFile,
    AgentMessage, AgentMessageId, AgentSession, AgentSessionId, AgentTool, AgentToolId,
    AgentToolKind, AgentUpdate, AgentUsage, KnowledgeFileId, KnowledgeFileMeta, SessionView,
    UsageBucket,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sqlx::sqlite::SqliteRow;
use sqlx::{Sqlite, SqliteConnection, Transaction};

use crate::SqliteStore;
use crate::util::{
    from_json, from_ms, from_ms_opt, int, int_opt, invalid_data, is_foreign_key, map_sqlx,
    map_unique, parse_enum, parse_id, text, text_opt, to_json, to_ms, truncate,
};

fn unsigned(row: &SqliteRow, column: &str) -> Result<u64, StoreError> {
    u64::try_from(int(row, column)?).map_err(|_| invalid_data("count"))
}

fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// A count of one write, capped at [`MAX_TOKENS`].
fn capped(value: u64) -> i64 {
    signed(value.min(MAX_TOKENS))
}

fn json_column<T: DeserializeOwned>(row: &SqliteRow, column: &str) -> Result<T, StoreError> {
    from_json(&text(row, column)?)
}

/// Reads a unit enum stored as its JSON name.
fn named<T: DeserializeOwned>(name: String) -> Result<T, StoreError> {
    serde_json::from_value(Value::String(name)).map_err(|_| invalid_data("kind"))
}

fn decode_agent(row: &SqliteRow) -> Result<Agent, StoreError> {
    Ok(Agent {
        id: parse_id(&text(row, "id")?)?,
        name: text(row, "name")?,
        slug: text(row, "slug")?,
        description: text(row, "description")?,
        instructions: text(row, "instructions")?,
        model: json_column(row, "model")?,
        memory: json_column(row, "memory")?,
        web_search: json_column(row, "web_search")?,
        guardrails: json_column(row, "guardrails")?,
        budget: json_column(row, "budget")?,
        schedule: json_column(row, "schedule")?,
        channels: Vec::new(),
        tools: Vec::new(),
        revision: unsigned(row, "revision")?,
        created_at: from_ms(int(row, "created_at")?)?,
        updated_at: from_ms(int(row, "updated_at")?)?,
    })
}

fn decode_channel(row: &SqliteRow) -> Result<AgentChannel, StoreError> {
    Ok(AgentChannel {
        id: parse_id(&text(row, "id")?)?,
        kind: named::<AgentChannelKind>(text(row, "kind")?)?,
        enabled: int(row, "enabled")? != 0,
        config: json_column(row, "config")?,
    })
}

fn decode_tool(row: &SqliteRow) -> Result<AgentTool, StoreError> {
    Ok(AgentTool {
        id: parse_id(&text(row, "id")?)?,
        kind: named::<AgentToolKind>(text(row, "kind")?)?,
        name: text(row, "name")?,
        description: text(row, "description")?,
        workflow_id: parse_id(&text(row, "workflow_id")?)?,
        trigger_node: text_opt(row, "trigger_node")?,
        parameters: json_column(row, "parameters")?,
        enabled: int(row, "enabled")? != 0,
    })
}

/// Reads all agents, or one, with their channels and tools in three queries.
///
/// The caller holds a transaction, so the queries see one state.
async fn load_agents(
    conn: &mut SqliteConnection,
    id: Option<&str>,
) -> Result<Vec<Agent>, StoreError> {
    let rows = match id {
        Some(id) => sqlx::query("SELECT * FROM agents WHERE id = ?").bind(id),
        None => sqlx::query("SELECT * FROM agents ORDER BY id"),
    }
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx)?;
    let mut agents = rows
        .iter()
        .map(decode_agent)
        .collect::<Result<Vec<_>, _>>()?;
    if agents.is_empty() {
        return Ok(agents);
    }
    let index: HashMap<String, usize> = agents
        .iter()
        .enumerate()
        .map(|(i, agent)| (agent.id.to_string(), i))
        .collect();

    let channels = match id {
        Some(id) => {
            sqlx::query("SELECT * FROM agent_channels WHERE agent_id = ? ORDER BY position, id")
                .bind(id)
        }
        None => sqlx::query("SELECT * FROM agent_channels ORDER BY agent_id, position, id"),
    }
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx)?;
    for row in &channels {
        if let Some(&i) = index.get(&text(row, "agent_id")?) {
            agents[i].channels.push(decode_channel(row)?);
        }
    }

    let tools = match id {
        Some(id) => {
            sqlx::query("SELECT * FROM agent_tools WHERE agent_id = ? ORDER BY position, id")
                .bind(id)
        }
        None => sqlx::query("SELECT * FROM agent_tools ORDER BY agent_id, position, id"),
    }
    .fetch_all(&mut *conn)
    .await
    .map_err(map_sqlx)?;
    for row in &tools {
        if let Some(&i) = index.get(&text(row, "agent_id")?) {
            agents[i].tools.push(decode_tool(row)?);
        }
    }
    Ok(agents)
}

async fn load_agent(conn: &mut SqliteConnection, id: AgentId) -> Result<Agent, StoreError> {
    load_agents(conn, Some(&id.to_string()))
        .await?
        .pop()
        .ok_or_else(|| StoreError::not_found("agent", id))
}

/// Inserts a channel, or updates the agent's channel with the same ID.
async fn write_channel(
    tx: &mut Transaction<'_, Sqlite>,
    agent_id: &str,
    channel: &AgentChannel,
    position: i64,
    now: i64,
) -> Result<(), StoreError> {
    let result = sqlx::query(
        "INSERT INTO agent_channels \
             (id, agent_id, kind, enabled, config, position, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7) \
         ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, enabled = excluded.enabled, \
             config = excluded.config, position = excluded.position, \
             updated_at = excluded.updated_at \
         WHERE agent_id = excluded.agent_id",
    )
    .bind(channel.id.to_string())
    .bind(agent_id)
    .bind(channel.kind.as_str())
    .bind(channel.enabled)
    .bind(to_json(&channel.config)?)
    .bind(position)
    .bind(now)
    .execute(&mut **tx)
    .await
    .map_err(|e| map_unique(e, "channel of this kind"))?;
    // No row changed: the ID belongs to another agent.
    if result.rows_affected() == 0 {
        return Err(StoreError::AlreadyExists("channel"));
    }
    Ok(())
}

async fn write_tool(
    tx: &mut Transaction<'_, Sqlite>,
    agent_id: &str,
    tool: &AgentTool,
    position: i64,
    created_at: i64,
) -> Result<(), StoreError> {
    let AgentToolKind::Workflow = tool.kind;
    sqlx::query(
        "INSERT INTO agent_tools (id, agent_id, kind, name, description, workflow_id, \
             trigger_node, parameters, enabled, position, created_at) \
         VALUES (?, ?, 'workflow', ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(tool.id.to_string())
    .bind(agent_id)
    .bind(&tool.name)
    .bind(&tool.description)
    .bind(tool.workflow_id.to_string())
    .bind(&tool.trigger_node)
    .bind(to_json(&tool.parameters)?)
    .bind(tool.enabled)
    .bind(position)
    .bind(created_at)
    .execute(&mut **tx)
    .await
    .map_err(|e| map_unique(e, "tool with this ID or name"))?;
    Ok(())
}

/// Writes the agent's own columns, inserting or replacing by ID.
async fn write_agent(
    tx: &mut Transaction<'_, Sqlite>,
    agent: &Agent,
    insert: bool,
) -> Result<(), StoreError> {
    // Both statements take the same values in the same order.
    let sql = if insert {
        "INSERT INTO agents (name, slug, description, instructions, model, memory, web_search, \
             guardrails, budget, schedule, revision, created_at, updated_at, id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
    } else {
        "UPDATE agents SET name = ?, slug = ?, description = ?, instructions = ?, model = ?, \
             memory = ?, web_search = ?, guardrails = ?, budget = ?, schedule = ?, \
             revision = ?, created_at = ?, updated_at = ? WHERE id = ?"
    };
    sqlx::query(sql)
        .bind(&agent.name)
        .bind(&agent.slug)
        .bind(&agent.description)
        .bind(&agent.instructions)
        .bind(to_json(&agent.model)?)
        .bind(to_json(&agent.memory)?)
        .bind(to_json(&agent.web_search)?)
        .bind(to_json(&agent.guardrails)?)
        .bind(to_json(&agent.budget)?)
        .bind(to_json(&agent.schedule)?)
        .bind(signed(agent.revision))
        .bind(to_ms(agent.created_at))
        .bind(to_ms(agent.updated_at))
        .bind(agent.id.to_string())
        .execute(&mut **tx)
        .await
        .map_err(|e| map_unique(e, "agent with this ID or slug"))?;
    Ok(())
}

/// Makes the agent's channels and tools those of `agent`.
async fn write_parts(
    tx: &mut Transaction<'_, Sqlite>,
    agent: &Agent,
    now: i64,
) -> Result<(), StoreError> {
    let id = agent.id.to_string();
    let keep: Vec<String> = agent.channels.iter().map(|c| c.id.to_string()).collect();
    // Kept channels are updated in place, because their events cascade from them.
    sqlx::query(
        "DELETE FROM agent_channels WHERE agent_id = ? \
         AND id NOT IN (SELECT value FROM json_each(?))",
    )
    .bind(&id)
    .bind(to_json(&keep)?)
    .execute(&mut **tx)
    .await
    .map_err(map_sqlx)?;
    // Frees every kind first, so that two channels can swap kinds.
    sqlx::query("UPDATE agent_channels SET kind = id WHERE agent_id = ?")
        .bind(&id)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx)?;
    for (position, channel) in (0..).zip(&agent.channels) {
        write_channel(tx, &id, channel, position, now).await?;
    }

    let created: HashMap<String, i64> =
        sqlx::query_as("SELECT id, created_at FROM agent_tools WHERE agent_id = ?")
            .bind(&id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_sqlx)?
            .into_iter()
            .collect();
    sqlx::query("DELETE FROM agent_tools WHERE agent_id = ?")
        .bind(&id)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx)?;
    for (position, tool) in (0..).zip(&agent.tools) {
        let created_at = created.get(&tool.id.to_string()).copied().unwrap_or(now);
        write_tool(tx, &id, tool, position, created_at).await?;
    }
    Ok(())
}

/// Applies a change to a stored agent as its next revision.
async fn save(
    mut tx: Transaction<'_, Sqlite>,
    mut agent: Agent,
    now: DateTime<Utc>,
) -> Result<Agent, StoreError> {
    check_agent_parts(&agent.channels, &agent.tools)?;
    agent.revision += 1;
    agent.updated_at = truncate(now);
    write_agent(&mut tx, &agent, false).await?;
    write_parts(&mut tx, &agent, to_ms(now)).await?;
    tx.commit().await.map_err(map_sqlx)?;
    Ok(agent)
}

impl SqliteStore {
    /// Reads agents and their parts from one snapshot.
    async fn read_agents(&self, id: Option<&str>) -> Result<Vec<Agent>, StoreError> {
        let mut tx = self.reader().begin().await.map_err(map_sqlx)?;
        load_agents(&mut tx, id).await
    }
}

#[async_trait]
impl AgentStore for SqliteStore {
    async fn create_agent(&self, mut agent: Agent) -> Result<Agent, StoreError> {
        check_agent_parts(&agent.channels, &agent.tools)?;
        agent.revision = 1;
        agent.created_at = truncate(agent.created_at);
        agent.updated_at = truncate(agent.updated_at);
        let mut tx = self.begin_write().await?;
        write_agent(&mut tx, &agent, true).await?;
        write_parts(&mut tx, &agent, to_ms(agent.created_at)).await?;
        tx.commit().await.map_err(map_sqlx)?;
        Ok(agent)
    }

    async fn get_agent(&self, id: AgentId) -> Result<Option<Agent>, StoreError> {
        Ok(self.read_agents(Some(&id.to_string())).await?.pop())
    }

    async fn find_agent_by_slug(&self, slug: &str) -> Result<Option<Agent>, StoreError> {
        let mut tx = self.reader().begin().await.map_err(map_sqlx)?;
        let id: Option<String> = sqlx::query_scalar("SELECT id FROM agents WHERE slug = ?")
            .bind(slug)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx)?;
        match id {
            Some(id) => Ok(load_agents(&mut tx, Some(&id)).await?.pop()),
            None => Ok(None),
        }
    }

    async fn list_agents(&self) -> Result<Vec<Agent>, StoreError> {
        self.read_agents(None).await
    }

    async fn update_agent(
        &self,
        id: AgentId,
        update: AgentUpdate,
        now: DateTime<Utc>,
    ) -> Result<Agent, StoreError> {
        let mut tx = self.begin_write().await?;
        let old = load_agent(&mut tx, id).await?;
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
        save(tx, agent, now).await
    }

    async fn delete_agent(&self, id: AgentId) -> Result<(), StoreError> {
        // One statement: the cascades and triggers belong to its transaction.
        let result = sqlx::query("DELETE FROM agents WHERE id = ?")
            .bind(id.to_string())
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;
        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("agent", id));
        }
        Ok(())
    }

    async fn get_agent_channel(
        &self,
        id: AgentChannelId,
    ) -> Result<Option<(AgentId, AgentChannel)>, StoreError> {
        sqlx::query("SELECT * FROM agent_channels WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(self.reader())
            .await
            .map_err(map_sqlx)?
            .map(|row| Ok((parse_id(&text(&row, "agent_id")?)?, decode_channel(&row)?)))
            .transpose()
    }

    async fn put_agent_channel(
        &self,
        agent_id: AgentId,
        channel: AgentChannel,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        let mut agent = load_agent(&mut tx, agent_id).await?;
        match agent.channels.iter_mut().find(|c| c.id == channel.id) {
            Some(old) => *old = channel,
            None => agent.channels.push(channel),
        }
        save(tx, agent, now).await.map(drop)
    }

    async fn delete_agent_channel(
        &self,
        agent_id: AgentId,
        id: AgentChannelId,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        let mut agent = load_agent(&mut tx, agent_id).await?;
        let before = agent.channels.len();
        agent.channels.retain(|c| c.id != id);
        if agent.channels.len() == before {
            return Err(StoreError::not_found("channel", id));
        }
        save(tx, agent, now).await.map(drop)
    }

    async fn put_agent_tool(
        &self,
        agent_id: AgentId,
        tool: AgentTool,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        let mut agent = load_agent(&mut tx, agent_id).await?;
        match agent.tools.iter_mut().find(|t| t.id == tool.id) {
            Some(old) => *old = tool,
            None => agent.tools.push(tool),
        }
        save(tx, agent, now).await.map(drop)
    }

    async fn delete_agent_tool(
        &self,
        agent_id: AgentId,
        id: AgentToolId,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        let mut agent = load_agent(&mut tx, agent_id).await?;
        let before = agent.tools.len();
        agent.tools.retain(|t| t.id != id);
        if agent.tools.len() == before {
            return Err(StoreError::not_found("tool", id));
        }
        save(tx, agent, now).await.map(drop)
    }

    async fn record_channel_event(
        &self,
        channel_id: AgentChannelId,
        external_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, StoreError> {
        let result = sqlx::query(
            "INSERT INTO agent_channel_events (channel_id, external_id, created_at) \
             VALUES (?, ?, ?) ON CONFLICT (channel_id, external_id) DO NOTHING",
        )
        .bind(channel_id.to_string())
        .bind(external_id)
        .bind(to_ms(now))
        .execute(self.writer())
        .await
        .map_err(|e| {
            if is_foreign_key(&e) {
                StoreError::not_found("channel", channel_id)
            } else {
                map_sqlx(e)
            }
        })?;
        Ok(result.rows_affected() == 1)
    }

    async fn prune_channel_events(&self, before: DateTime<Utc>) -> Result<u64, StoreError> {
        let result = sqlx::query("DELETE FROM agent_channel_events WHERE created_at < ?")
            .bind(to_ms(before))
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;
        Ok(result.rows_affected())
    }

    async fn schedule_last_fired(
        &self,
        agent_id: AgentId,
    ) -> Result<Option<DateTime<Utc>>, StoreError> {
        let at: Option<i64> =
            sqlx::query_scalar("SELECT last_fired_at FROM agent_schedule_state WHERE agent_id = ?")
                .bind(agent_id.to_string())
                .fetch_optional(self.reader())
                .await
                .map_err(map_sqlx)?;
        from_ms_opt(at)
    }

    async fn set_schedule_last_fired(
        &self,
        agent_id: AgentId,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO agent_schedule_state (agent_id, last_fired_at) VALUES (?, ?) \
             ON CONFLICT (agent_id) DO UPDATE SET last_fired_at = excluded.last_fired_at",
        )
        .bind(agent_id.to_string())
        .bind(to_ms(at))
        .execute(self.writer())
        .await
        .map_err(|e| {
            if is_foreign_key(&e) {
                StoreError::not_found("agent", agent_id)
            } else {
                map_sqlx(e)
            }
        })?;
        Ok(())
    }
}

fn decode_file_meta(row: &SqliteRow, id_column: &str) -> Result<KnowledgeFileMeta, StoreError> {
    Ok(KnowledgeFileMeta {
        id: parse_id(&text(row, id_column)?)?,
        name: text(row, "name")?,
        filename: text(row, "filename")?,
        format: text(row, "format")?,
        size_bytes: unsigned(row, "size_bytes")?,
        created_at: from_ms(int(row, "created_at")?)?,
    })
}

async fn require_agent(tx: &mut Transaction<'_, Sqlite>, id: AgentId) -> Result<(), StoreError> {
    let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM agents WHERE id = ?")
        .bind(id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx)?;
    found
        .map(drop)
        .ok_or_else(|| StoreError::not_found("agent", id))
}

#[async_trait]
impl AgentKnowledgeStore for SqliteStore {
    async fn add_knowledge_file(
        &self,
        file: AgentKnowledgeFile,
        chunks: Vec<AgentChunk>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        require_agent(&mut tx, file.agent_id).await?;
        if chunks
            .iter()
            .any(|c| c.agent_id != file.agent_id || c.file_id != file.id)
        {
            return Err(StoreError::Conflict("a chunk belongs to another file"));
        }
        let (agent_id, file_id) = (file.agent_id.to_string(), file.id.to_string());
        sqlx::query(
            "INSERT INTO agent_knowledge_files \
                 (id, agent_id, name, filename, format, content, size_bytes, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&file_id)
        .bind(&agent_id)
        .bind(&file.name)
        .bind(&file.filename)
        .bind(&file.format)
        .bind(&file.content)
        .bind(signed(file.size_bytes))
        .bind(to_ms(file.created_at))
        .execute(&mut *tx)
        .await
        .map_err(|e| map_unique(e, "knowledge file"))?;
        for chunk in &chunks {
            sqlx::query(
                "INSERT INTO agent_knowledge_chunks (id, agent_id, file_id, idx, text) \
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(chunk.id.to_string())
            .bind(&agent_id)
            .bind(&file_id)
            .bind(i64::from(chunk.idx))
            .bind(&chunk.text)
            .execute(&mut *tx)
            .await
            .map_err(|e| map_unique(e, "knowledge chunk"))?;
        }
        tx.commit().await.map_err(map_sqlx)
    }

    async fn get_knowledge_file(
        &self,
        agent_id: AgentId,
        id: KnowledgeFileId,
    ) -> Result<Option<AgentKnowledgeFile>, StoreError> {
        sqlx::query("SELECT * FROM agent_knowledge_files WHERE id = ? AND agent_id = ?")
            .bind(id.to_string())
            .bind(agent_id.to_string())
            .fetch_optional(self.reader())
            .await
            .map_err(map_sqlx)?
            .map(|row| {
                let meta = decode_file_meta(&row, "id")?;
                Ok(AgentKnowledgeFile {
                    id: meta.id,
                    agent_id,
                    name: meta.name,
                    filename: meta.filename,
                    format: meta.format,
                    content: text(&row, "content")?,
                    size_bytes: meta.size_bytes,
                    created_at: meta.created_at,
                })
            })
            .transpose()
    }

    async fn list_knowledge_files(
        &self,
        agent_id: AgentId,
    ) -> Result<Vec<KnowledgeFileMeta>, StoreError> {
        sqlx::query(
            "SELECT id, name, filename, format, size_bytes, created_at \
             FROM agent_knowledge_files WHERE agent_id = ? ORDER BY created_at, id",
        )
        .bind(agent_id.to_string())
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?
        .iter()
        .map(|row| decode_file_meta(row, "id"))
        .collect()
    }

    async fn delete_knowledge_file(
        &self,
        agent_id: AgentId,
        id: KnowledgeFileId,
    ) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM agent_knowledge_files WHERE id = ? AND agent_id = ?")
            .bind(id.to_string())
            .bind(agent_id.to_string())
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;
        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("knowledge file", id));
        }
        Ok(())
    }

    async fn search_chunks(
        &self,
        agent_id: AgentId,
        query: &str,
        limit: u32,
    ) -> Result<Vec<ChunkHit>, StoreError> {
        // Quoting keeps words such as OR and NEAR from being read as operators.
        let expression = search_tokens(query)
            .iter()
            .map(|token| format!("\"{token}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        if expression.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query(
            "SELECT c.id AS chunk_id, c.idx, c.text AS chunk_text, f.id AS file_id, f.name, \
                 f.filename, f.format, f.size_bytes, f.created_at \
             FROM agent_knowledge_fts \
             JOIN agent_knowledge_chunks c ON c.seq = agent_knowledge_fts.rowid \
             JOIN agent_knowledge_files f ON f.id = c.file_id \
             WHERE agent_knowledge_fts MATCH ? AND c.agent_id = ? \
             ORDER BY bm25(agent_knowledge_fts), c.idx, c.file_id LIMIT ?",
        )
        .bind(expression)
        .bind(agent_id.to_string())
        .bind(i64::from(limit))
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?;
        rows.iter()
            .map(|row| {
                let file = decode_file_meta(row, "file_id")?;
                Ok(ChunkHit {
                    chunk: AgentChunk {
                        id: parse_id(&text(row, "chunk_id")?)?,
                        agent_id,
                        file_id: file.id,
                        idx: u32::try_from(int(row, "idx")?)
                            .map_err(|_| invalid_data("chunk position"))?,
                        text: text(row, "chunk_text")?,
                    },
                    file,
                })
            })
            .collect()
    }
}

fn decode_session(row: &SqliteRow) -> Result<AgentSession, StoreError> {
    Ok(AgentSession {
        id: parse_id(&text(row, "id")?)?,
        agent_id: parse_id(&text(row, "agent_id")?)?,
        channel: text(row, "channel")?,
        session_key: text(row, "session_key")?,
        title: text(row, "title")?,
        external_user: text_opt(row, "external_user")?,
        created_at: from_ms(int(row, "created_at")?)?,
        updated_at: from_ms(int(row, "updated_at")?)?,
    })
}

fn decode_session_view(row: &SqliteRow) -> Result<SessionView, StoreError> {
    let session = decode_session(row)?;
    Ok(SessionView {
        id: session.id,
        channel: session.channel,
        session_key: session.session_key,
        title: session.title,
        external_user: session.external_user,
        message_count: unsigned(row, "message_count")?,
        tokens_in: unsigned(row, "tokens_in")?,
        tokens_out: unsigned(row, "tokens_out")?,
        created_at: session.created_at,
        updated_at: session.updated_at,
    })
}

fn decode_message(row: &SqliteRow) -> Result<AgentMessage, StoreError> {
    Ok(AgentMessage {
        id: parse_id(&text(row, "id")?)?,
        agent_id: parse_id(&text(row, "agent_id")?)?,
        session_id: parse_id(&text(row, "session_id")?)?,
        role: parse_enum(&text(row, "role")?, "message role")?,
        content: text(row, "content")?,
        tool_calls: json_column(row, "tool_calls")?,
        tool_call_id: text_opt(row, "tool_call_id")?,
        name: text_opt(row, "name")?,
        model: text_opt(row, "model")?,
        tokens_in: unsigned(row, "tokens_in")?,
        tokens_out: unsigned(row, "tokens_out")?,
        error: text_opt(row, "error")?,
        created_at: from_ms(int(row, "created_at")?)?,
    })
}

/// Session rows with their totals, for one agent and optionally one channel.
macro_rules! session_list {
    ($filter:literal) => {
        concat!(
            "SELECT s.*, COUNT(m.seq) AS message_count, \
                 COALESCE(SUM(m.tokens_in), 0) AS tokens_in, \
                 COALESCE(SUM(m.tokens_out), 0) AS tokens_out \
             FROM (SELECT * FROM agent_sessions WHERE agent_id = ?1 ",
            $filter,
            " ORDER BY updated_at DESC, id DESC LIMIT ?2 OFFSET ?3) s \
             LEFT JOIN agent_messages m ON m.session_id = s.id \
             GROUP BY s.id ORDER BY s.updated_at DESC, s.id DESC"
        )
    };
}

#[async_trait]
impl AgentSessionStore for SqliteStore {
    async fn find_or_create_agent_session(
        &self,
        session: AgentSession,
    ) -> Result<AgentSession, StoreError> {
        let mut tx = self.begin_write().await?;
        require_agent(&mut tx, session.agent_id).await?;
        let found = sqlx::query(
            "SELECT * FROM agent_sessions \
             WHERE agent_id = ? AND channel = ? AND session_key = ?",
        )
        .bind(session.agent_id.to_string())
        .bind(&session.channel)
        .bind(&session.session_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx)?;
        if let Some(row) = found {
            return decode_session(&row);
        }
        sqlx::query(
            "INSERT INTO agent_sessions (id, agent_id, channel, session_key, title, \
                 external_user, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(session.id.to_string())
        .bind(session.agent_id.to_string())
        .bind(&session.channel)
        .bind(&session.session_key)
        .bind(&session.title)
        .bind(&session.external_user)
        .bind(to_ms(session.created_at))
        .bind(to_ms(session.updated_at))
        .execute(&mut *tx)
        .await
        .map_err(|e| map_unique(e, "session"))?;
        tx.commit().await.map_err(map_sqlx)?;
        Ok(AgentSession {
            created_at: truncate(session.created_at),
            updated_at: truncate(session.updated_at),
            ..session
        })
    }

    async fn get_agent_session(
        &self,
        agent_id: AgentId,
        id: AgentSessionId,
    ) -> Result<Option<AgentSession>, StoreError> {
        sqlx::query("SELECT * FROM agent_sessions WHERE id = ? AND agent_id = ?")
            .bind(id.to_string())
            .bind(agent_id.to_string())
            .fetch_optional(self.reader())
            .await
            .map_err(map_sqlx)?
            .map(|row| decode_session(&row))
            .transpose()
    }

    async fn list_agent_sessions(
        &self,
        agent_id: AgentId,
        filter: &SessionFilter,
    ) -> Result<SessionPage, StoreError> {
        let sql = if filter.channel.is_some() {
            session_list!("AND channel = ?4")
        } else {
            session_list!("")
        };
        // Both queries read one snapshot.
        let mut tx = self.reader().begin().await.map_err(map_sqlx)?;
        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM agent_sessions \
             WHERE agent_id = ?1 AND (?2 IS NULL OR channel = ?2)",
        )
        .bind(agent_id.to_string())
        .bind(&filter.channel)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx)?;
        let mut query = sqlx::query(sql)
            .bind(agent_id.to_string())
            .bind(i64::from(filter.limit))
            .bind(signed(filter.offset));
        if let Some(channel) = &filter.channel {
            query = query.bind(channel);
        }
        let sessions = query
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx)?
            .iter()
            .map(decode_session_view)
            .collect::<Result<_, _>>()?;
        Ok(SessionPage {
            sessions,
            total: u64::try_from(total).map_err(|_| invalid_data("count"))?,
        })
    }

    async fn list_agent_messages(
        &self,
        agent_id: AgentId,
        session_id: AgentSessionId,
        last: Option<u32>,
    ) -> Result<Vec<AgentMessage>, StoreError> {
        // The newest are picked first; -1 means no limit.
        sqlx::query(
            "SELECT * FROM (SELECT * FROM agent_messages \
                 WHERE session_id = ? AND agent_id = ? \
                 ORDER BY created_at DESC, seq DESC LIMIT ?) \
             ORDER BY created_at, seq",
        )
        .bind(session_id.to_string())
        .bind(agent_id.to_string())
        .bind(last.map_or(-1, i64::from))
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?
        .iter()
        .map(decode_message)
        .collect()
    }

    async fn delete_agent_session(
        &self,
        agent_id: AgentId,
        id: AgentSessionId,
    ) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM agent_sessions WHERE id = ? AND agent_id = ?")
            .bind(id.to_string())
            .bind(agent_id.to_string())
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;
        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("session", id));
        }
        Ok(())
    }

    async fn append_agent_message(&self, message: AgentMessage) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        let at = to_ms(message.created_at);
        let session = sqlx::query(
            "UPDATE agent_sessions SET updated_at = MAX(updated_at, ?) \
             WHERE id = ? AND agent_id = ?",
        )
        .bind(at)
        .bind(message.session_id.to_string())
        .bind(message.agent_id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx)?;
        if session.rows_affected() == 0 {
            return Err(StoreError::not_found("session", message.session_id));
        }
        sqlx::query(
            "INSERT INTO agent_messages (id, agent_id, session_id, role, content, tool_calls, \
                 tool_call_id, name, model, tokens_in, tokens_out, error, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(message.id.to_string())
        .bind(message.agent_id.to_string())
        .bind(message.session_id.to_string())
        .bind(message.role.as_str())
        .bind(&message.content)
        .bind(to_json(&message.tool_calls)?)
        .bind(&message.tool_call_id)
        .bind(&message.name)
        .bind(&message.model)
        .bind(capped(message.tokens_in))
        .bind(capped(message.tokens_out))
        .bind(&message.error)
        .bind(at)
        .execute(&mut *tx)
        .await
        .map_err(|e| map_unique(e, "message"))?;
        tx.commit().await.map_err(map_sqlx)
    }

    async fn set_agent_message_error(
        &self,
        id: AgentMessageId,
        error: &str,
    ) -> Result<(), StoreError> {
        let result = sqlx::query("UPDATE agent_messages SET error = ? WHERE id = ?")
            .bind(error)
            .bind(id.to_string())
            .execute(self.writer())
            .await
            .map_err(map_sqlx)?;
        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("message", id));
        }
        Ok(())
    }
}

/// The stored form of a day, such as `2026-03-01`.
fn day_text(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

#[async_trait]
impl AgentUsageStore for SqliteStore {
    async fn add_usage(
        &self,
        agent_id: AgentId,
        day: NaiveDate,
        usage: UsageBucket,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO agent_usage (agent_id, day, tokens_in, tokens_out, requests) \
             VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT (agent_id, day) DO UPDATE SET \
                 tokens_in = tokens_in + excluded.tokens_in, \
                 tokens_out = tokens_out + excluded.tokens_out, \
                 requests = requests + excluded.requests",
        )
        .bind(agent_id.to_string())
        .bind(day_text(day))
        .bind(capped(usage.tokens_in))
        .bind(capped(usage.tokens_out))
        .bind(capped(usage.requests))
        .execute(self.writer())
        .await
        .map_err(|e| {
            if is_foreign_key(&e) {
                StoreError::not_found("agent", agent_id)
            } else {
                map_sqlx(e)
            }
        })?;
        Ok(())
    }

    async fn agent_usage(
        &self,
        agent_id: AgentId,
        today: NaiveDate,
    ) -> Result<AgentUsage, StoreError> {
        let month = format!("{:04}-{:02}-", today.year(), today.month());
        let row = sqlx::query(
            "SELECT COALESCE(SUM(tokens_in), 0) AS month_in, \
                 COALESCE(SUM(tokens_out), 0) AS month_out, \
                 COALESCE(SUM(requests), 0) AS month_requests, \
                 SUM(CASE WHEN day = ?2 THEN tokens_in END) AS day_in, \
                 SUM(CASE WHEN day = ?2 THEN tokens_out END) AS day_out, \
                 SUM(CASE WHEN day = ?2 THEN requests END) AS day_requests \
             FROM agent_usage WHERE agent_id = ?1 AND day BETWEEN ?3 AND ?4",
        )
        .bind(agent_id.to_string())
        .bind(day_text(today))
        .bind(format!("{month}01"))
        .bind(format!("{month}31"))
        .fetch_one(self.reader())
        .await
        .map_err(map_sqlx)?;
        let today_count = |column| -> Result<u64, StoreError> {
            u64::try_from(int_opt(&row, column)?.unwrap_or(0)).map_err(|_| invalid_data("count"))
        };
        Ok(AgentUsage {
            today: UsageBucket {
                tokens_in: today_count("day_in")?,
                tokens_out: today_count("day_out")?,
                requests: today_count("day_requests")?,
            },
            month: UsageBucket {
                tokens_in: unsigned(&row, "month_in")?,
                tokens_out: unsigned(&row, "month_out")?,
                requests: unsigned(&row, "month_requests")?,
            },
        })
    }
}
