-- Initial schema: workflows, runs, waits, configuration, and auth.

CREATE TABLE workflows (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    draft TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    published_version_id TEXT REFERENCES workflow_versions (id) ON DELETE SET NULL,
    archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX workflows_updated_idx ON workflows (archived, updated_at, id);
CREATE INDEX workflows_created_idx ON workflows (archived, created_at, id);
CREATE INDEX workflows_name_idx ON workflows (archived, lower(name), id);

CREATE TABLE workflow_versions (
    id TEXT PRIMARY KEY NOT NULL,
    workflow_id TEXT NOT NULL REFERENCES workflows (id) ON DELETE CASCADE,
    number INTEGER NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    definition TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE (workflow_id, number)
);

CREATE TABLE active_triggers (
    workflow_id TEXT NOT NULL REFERENCES workflows (id) ON DELETE CASCADE,
    node_id TEXT NOT NULL,
    version_id TEXT NOT NULL REFERENCES workflow_versions (id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    method TEXT,
    path TEXT,
    PRIMARY KEY (workflow_id, node_id)
);

CREATE UNIQUE INDEX active_triggers_path_unique
    ON active_triggers (kind, COALESCE(method, ''), path)
    WHERE path IS NOT NULL;
CREATE INDEX active_triggers_lookup_idx ON active_triggers (kind, path, method);
CREATE INDEX active_triggers_version_idx ON active_triggers (version_id);

CREATE TABLE runs (
    id TEXT PRIMARY KEY NOT NULL,
    workflow_id TEXT NOT NULL REFERENCES workflows (id),
    version_id TEXT REFERENCES workflow_versions (id),
    definition TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    trigger_node TEXT NOT NULL,
    mode TEXT NOT NULL,
    status TEXT NOT NULL,
    parent_run_id TEXT,
    parent_node_id TEXT,
    parent_depth INTEGER,
    error TEXT,
    input TEXT NOT NULL,
    target_node TEXT,
    reuse TEXT NOT NULL,
    dedupe_key TEXT,
    created_at INTEGER NOT NULL,
    started_at INTEGER,
    ended_at INTEGER
);

CREATE UNIQUE INDEX runs_dedupe_key_unique ON runs (dedupe_key)
    WHERE dedupe_key IS NOT NULL;
CREATE INDEX runs_created_idx ON runs (created_at, id);
CREATE INDEX runs_workflow_created_idx ON runs (workflow_id, created_at, id);
CREATE INDEX runs_status_created_idx ON runs (status, created_at, id);
CREATE INDEX runs_mode_created_idx ON runs (mode, created_at, id);
CREATE INDEX runs_trigger_created_idx ON runs (trigger_node, created_at, id);
CREATE INDEX runs_parent_created_idx ON runs (parent_run_id, created_at, id);
CREATE INDEX runs_ended_idx ON runs (ended_at, id) WHERE ended_at IS NOT NULL;
CREATE INDEX runs_interrupted_idx ON runs (created_at, id)
    WHERE status IN ('queued', 'running');

CREATE TABLE run_steps (
    run_id TEXT NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
    node_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    status TEXT NOT NULL,
    attempts INTEGER NOT NULL,
    input TEXT NOT NULL,
    output TEXT,
    error TEXT,
    logs TEXT NOT NULL,
    started_at INTEGER,
    ended_at INTEGER,
    PRIMARY KEY (run_id, node_id)
);

CREATE INDEX run_steps_seq_idx ON run_steps (run_id, seq, node_id);

CREATE TABLE suspensions (
    id TEXT PRIMARY KEY NOT NULL,
    run_id TEXT NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
    node_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    token_hash BLOB,
    wake_at INTEGER,
    page TEXT NOT NULL,
    child_run_ids TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    claimed_at INTEGER,
    resume_data TEXT,
    cancelled_at INTEGER
);

CREATE UNIQUE INDEX suspensions_token_unique ON suspensions (token_hash)
    WHERE token_hash IS NOT NULL;
CREATE INDEX suspensions_run_idx ON suspensions (run_id, created_at, id);
CREATE INDEX suspensions_due_idx ON suspensions (wake_at, id)
    WHERE wake_at IS NOT NULL AND claimed_at IS NULL AND cancelled_at IS NULL;
CREATE INDEX suspensions_claimed_idx ON suspensions (created_at, id)
    WHERE claimed_at IS NOT NULL;

CREATE TABLE suspension_children (
    suspension_id TEXT NOT NULL REFERENCES suspensions (id) ON DELETE CASCADE,
    child_run_id TEXT NOT NULL,
    PRIMARY KEY (suspension_id, child_run_id)
);

CREATE INDEX suspension_children_child_idx
    ON suspension_children (child_run_id, suspension_id);

CREATE TABLE credentials (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    type TEXT NOT NULL,
    nonce BLOB NOT NULL,
    ciphertext BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE variables (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE chat_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workflow_id TEXT NOT NULL REFERENCES workflows (id) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX chat_messages_session_idx
    ON chat_messages (workflow_id, session_id, id);

CREATE TABLE schedule_state (
    workflow_id TEXT NOT NULL REFERENCES workflows (id) ON DELETE CASCADE,
    node_id TEXT NOT NULL,
    last_fired_at INTEGER NOT NULL,
    PRIMARY KEY (workflow_id, node_id)
);

CREATE TABLE owner (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    password_hash TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE sessions (
    id TEXT PRIMARY KEY NOT NULL,
    token_hash BLOB NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    user_agent TEXT,
    ip TEXT
);

CREATE INDEX sessions_expires_idx ON sessions (expires_at);

CREATE TABLE api_tokens (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    token_hash BLOB NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER
);

CREATE TABLE settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
