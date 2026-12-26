//! The agent tables: migration, cascading deletes, and search.

#![allow(clippy::expect_used, clippy::unwrap_used)] // Test code panics on failure.

use chrono::{DateTime, Utc};
use ironpipe_core::store::{AgentKnowledgeStore, AgentSessionStore, AgentStore, AgentUsageStore};
use ironpipe_core::{
    Agent, AgentChannel, AgentChannelId, AgentChannelKind, AgentChunk, AgentChunkId, AgentId,
    AgentKnowledgeFile, AgentMessage, AgentMessageId, AgentRole, AgentSession, AgentSessionId,
    AgentTool, AgentToolId, AgentToolKind, KnowledgeFileId, UsageBucket, WorkflowId,
};
use ironpipe_store::{MIGRATOR, SqliteStore};
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

const TABLES: [&str; 11] = [
    "agents",
    "agent_channels",
    "agent_tools",
    "agent_knowledge_files",
    "agent_knowledge_chunks",
    "agent_knowledge_fts",
    "agent_sessions",
    "agent_messages",
    "agent_usage",
    "agent_channel_events",
    "agent_schedule_state",
];

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(1_767_225_600_123).unwrap()
}

/// Creates an agent with a row in every table.
async fn fill(store: &SqliteStore) -> AgentId {
    let id = AgentId::new();
    let mut agent = Agent::new(id, "A", "a", now());
    let channel = AgentChannelId::new();
    agent.channels.push(AgentChannel {
        id: channel,
        kind: AgentChannelKind::Api,
        enabled: true,
        config: Default::default(),
    });
    agent.tools.push(AgentTool {
        id: AgentToolId::new(),
        kind: AgentToolKind::Workflow,
        name: "t".into(),
        description: String::new(),
        workflow_id: WorkflowId::new(),
        trigger_node: None,
        parameters: Default::default(),
        enabled: true,
    });
    store.create_agent(agent).await.unwrap();
    let file = AgentKnowledgeFile {
        id: KnowledgeFileId::new(),
        agent_id: id,
        name: "n".into(),
        filename: "n.md".into(),
        format: "md".into(),
        content: "apple".into(),
        size_bytes: 5,
        created_at: now(),
    };
    let chunk = AgentChunk {
        id: AgentChunkId::new(),
        agent_id: id,
        file_id: file.id,
        idx: 0,
        text: "apple".into(),
    };
    store.add_knowledge_file(file, vec![chunk]).await.unwrap();
    let session = store
        .find_or_create_agent_session(AgentSession {
            id: AgentSessionId::new(),
            agent_id: id,
            channel: "api".into(),
            session_key: "k".into(),
            title: "t".into(),
            external_user: None,
            created_at: now(),
            updated_at: now(),
        })
        .await
        .unwrap();
    store
        .append_agent_message(AgentMessage {
            id: AgentMessageId::new(),
            agent_id: id,
            session_id: session.id,
            role: AgentRole::User,
            content: "hi".into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            name: None,
            model: None,
            tokens_in: 1,
            tokens_out: 0,
            error: None,
            created_at: now(),
        })
        .await
        .unwrap();
    store
        .add_usage(id, now().date_naive(), UsageBucket::default())
        .await
        .unwrap();
    store
        .record_channel_event(channel, "e", now())
        .await
        .unwrap();
    store.set_schedule_last_fired(id, now()).await.unwrap();
    id
}

async fn connect(options: SqliteConnectOptions) -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap()
}

async fn rows(pool: &SqlitePool, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_database_of_the_first_version_gains_agents() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ironpipe.db");
    let first = Migrator::with_migrations(
        MIGRATOR
            .iter()
            .filter(|m| m.version == 1)
            .cloned()
            .collect(),
    );
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let pool = connect(options).await;
    first.run(&pool).await.unwrap();
    pool.close().await;

    let store = SqliteStore::open(&path).await.unwrap();
    let pool = connect(SqliteConnectOptions::new().filename(&path)).await;
    let applied: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(applied, [1, 2, 3]);
    pool.close().await;
    fill(&store).await;
    let hits = store
        .search_chunks(store.list_agents().await.unwrap()[0].id, "apple", 4)
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    store.close().await;
}

#[tokio::test]
async fn deleting_an_agent_leaves_no_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ironpipe.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let id = fill(&store).await;
    let pool = connect(SqliteConnectOptions::new().filename(&path)).await;
    for table in TABLES {
        assert_eq!(rows(&pool, table).await, 1, "{table}");
    }
    store.delete_agent(id).await.unwrap();
    for table in TABLES {
        assert_eq!(rows(&pool, table).await, 0, "{table}");
    }
    pool.close().await;
    store.close().await;
}

#[tokio::test]
async fn full_text_search_works_in_memory() {
    let pool = connect(SqliteConnectOptions::new().in_memory(true)).await;
    MIGRATOR.run(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO agent_knowledge_fts (text, agent_id, chunk_id) VALUES ('apple', 'a', 'c')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let found: String = sqlx::query_scalar(
        "SELECT chunk_id FROM agent_knowledge_fts WHERE agent_knowledge_fts MATCH '\"apple\"' \
         ORDER BY bm25(agent_knowledge_fts)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(found, "c");
}
