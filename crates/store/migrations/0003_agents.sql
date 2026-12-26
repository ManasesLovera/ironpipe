-- Agents: records, channels, tools, knowledge, sessions, usage, and dedupe state.

CREATE TABLE agents (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    slug TEXT NOT NULL UNIQUE,
    description TEXT NOT NULL,
    instructions TEXT NOT NULL,
    model TEXT NOT NULL,
    memory TEXT NOT NULL,
    web_search TEXT NOT NULL,
    guardrails TEXT NOT NULL,
    budget TEXT NOT NULL,
    schedule TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE agent_channels (
    id TEXT PRIMARY KEY NOT NULL,
    agent_id TEXT NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    config TEXT NOT NULL,
    position INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (agent_id, kind)
);

-- No foreign key to workflows: a tool whose workflow is gone reports an error to the model.
CREATE TABLE agent_tools (
    id TEXT PRIMARY KEY NOT NULL,
    agent_id TEXT NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    workflow_id TEXT NOT NULL,
    trigger_node TEXT,
    parameters TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    position INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE UNIQUE INDEX agent_tools_name_unique ON agent_tools (agent_id, upper(name));
-- The expression index above cannot serve lookups by agent alone.
CREATE INDEX agent_tools_agent_idx ON agent_tools (agent_id, position);

CREATE TABLE agent_knowledge_files (
    id TEXT PRIMARY KEY NOT NULL,
    agent_id TEXT NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    filename TEXT NOT NULL,
    format TEXT NOT NULL,
    content TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX agent_knowledge_files_agent_idx ON agent_knowledge_files (agent_id, created_at, id);

CREATE TABLE agent_knowledge_chunks (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    agent_id TEXT NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    file_id TEXT NOT NULL REFERENCES agent_knowledge_files (id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    text TEXT NOT NULL
);

CREATE INDEX agent_knowledge_chunks_file_idx ON agent_knowledge_chunks (file_id);
CREATE INDEX agent_knowledge_chunks_agent_idx ON agent_knowledge_chunks (agent_id);

CREATE VIRTUAL TABLE agent_knowledge_fts USING fts5 (
    text,
    agent_id UNINDEXED,
    chunk_id UNINDEXED
);

-- The triggers also run for cascaded deletes, so the index follows its chunks in the
-- same transaction. The FTS rowid is the chunk's seq.
CREATE TRIGGER agent_knowledge_chunks_indexed AFTER INSERT ON agent_knowledge_chunks
BEGIN
    INSERT INTO agent_knowledge_fts (rowid, text, agent_id, chunk_id)
    VALUES (new.seq, new.text, new.agent_id, new.id);
END;

CREATE TRIGGER agent_knowledge_chunks_unindexed AFTER DELETE ON agent_knowledge_chunks
BEGIN
    DELETE FROM agent_knowledge_fts WHERE rowid = old.seq;
END;

CREATE TABLE agent_sessions (
    id TEXT PRIMARY KEY NOT NULL,
    agent_id TEXT NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    channel TEXT NOT NULL,
    session_key TEXT NOT NULL,
    title TEXT NOT NULL,
    external_user TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (agent_id, channel, session_key)
);

CREATE INDEX agent_sessions_updated_idx ON agent_sessions (agent_id, updated_at, id);
CREATE INDEX agent_sessions_channel_idx ON agent_sessions (agent_id, channel, updated_at, id);

CREATE TABLE agent_messages (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    agent_id TEXT NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    session_id TEXT NOT NULL REFERENCES agent_sessions (id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    tool_calls TEXT NOT NULL,
    tool_call_id TEXT,
    name TEXT,
    model TEXT,
    tokens_in INTEGER NOT NULL,
    tokens_out INTEGER NOT NULL,
    error TEXT,
    created_at INTEGER NOT NULL
);

CREATE INDEX agent_messages_session_idx ON agent_messages (session_id, created_at, seq);
CREATE INDEX agent_messages_agent_idx ON agent_messages (agent_id);

CREATE TABLE agent_usage (
    agent_id TEXT NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    day TEXT NOT NULL,
    tokens_in INTEGER NOT NULL,
    tokens_out INTEGER NOT NULL,
    requests INTEGER NOT NULL,
    PRIMARY KEY (agent_id, day)
);

CREATE TABLE agent_channel_events (
    channel_id TEXT NOT NULL REFERENCES agent_channels (id) ON DELETE CASCADE,
    external_id TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (channel_id, external_id)
);

CREATE INDEX agent_channel_events_created_idx ON agent_channel_events (created_at);

CREATE TABLE agent_schedule_state (
    agent_id TEXT PRIMARY KEY NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    last_fired_at INTEGER NOT NULL
);
