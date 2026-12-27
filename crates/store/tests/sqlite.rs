//! Integration tests for `SqliteStore`.

#![allow(clippy::expect_used, clippy::unwrap_used)] // Test code panics on failure.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use ironpipe_core::store::{
    AuthStore, ClaimKey, ClaimOutcome, NewRun, RunFilter, RunStore, ScheduleStore, StepRecord,
    StoreError, Suspension, SuspensionStore, TokenHash, TriggerKind, TriggerSpec, VariableStore,
    WorkflowStore,
};
use ironpipe_core::testkit::conformance;
use ironpipe_core::{
    PortMap, ResumeData, RunId, RunMode, RunStatus, StepStatus, SuspendKind, SuspensionId,
    VersionId, Workflow, WorkflowId,
};
use ironpipe_store::SqliteStore;
use serde_json::json;
use sqlx::Row;
use sqlx::sqlite::SqlitePoolOptions;
use tempfile::TempDir;

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(1_767_225_600_123 + seconds * 1000).expect("valid time")
}

async fn open_temp() -> (TempDir, SqliteStore) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("ironpipe.db");
    let store = SqliteStore::open(&path).await.expect("open sqlite store");
    (dir, store)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn conforms_to_store_suite() {
    let dirs: Arc<Mutex<Vec<TempDir>>> = Arc::new(Mutex::new(Vec::new()));
    let dirs_ref = Arc::clone(&dirs);
    conformance::run_all(move || {
        let dirs = Arc::clone(&dirs_ref);
        async move {
            let (dir, store) = open_temp().await;
            dirs.lock().expect("dirs lock").push(dir);
            store
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fifty_concurrent_writers_finish_without_lock_errors() {
    let (_dir, store) = open_temp().await;
    let store = Arc::new(store);
    let wf = WorkflowId::new();
    store
        .create_workflow(wf, Workflow::new("Concurrent"), at(0))
        .await
        .expect("create workflow");

    let tasks: Vec<_> = (0..50usize)
        .map(|i| {
            let store = Arc::clone(&store);
            tokio::spawn(async move {
                store
                    .set_variable(&format!("k{i}"), json!(i))
                    .await
                    .expect("set variable");
                let run_id = RunId::new();
                store
                    .create_run(NewRun {
                        id: run_id,
                        workflow_id: wf,
                        version_id: None,
                        definition: Workflow::new("Concurrent"),
                        trigger_node: "start".into(),
                        mode: RunMode::Manual,
                        input: Vec::new(),
                        target_node: None,
                        reuse: BTreeMap::new(),
                        parent: None,
                        dedupe_key: None,
                        created_at: at(i as i64),
                    })
                    .await
                    .expect("create run");
                store
                    .save_step(
                        run_id,
                        StepRecord {
                            node_id: "start".into(),
                            seq: 1,
                            status: StepStatus::Success,
                            attempts: 1,
                            input: PortMap::new(),
                            output: None,
                            error: None,
                            logs: Vec::new(),
                            started_at: Some(at(i as i64)),
                            ended_at: Some(at(i as i64)),
                        },
                    )
                    .await
                    .expect("save step");
                store
                    .set_run_status(run_id, RunStatus::Success, None, at(i as i64 + 1))
                    .await
                    .expect("finish run");
            })
        })
        .collect();

    for task in tasks {
        task.await.expect("writer task");
    }

    let vars = store.list_variables().await.expect("list vars");
    assert_eq!(vars.len(), 50);
    let page = store
        .list_runs(&RunFilter {
            limit: 100,
            ..RunFilter::default()
        })
        .await
        .expect("list runs");
    assert_eq!(page.runs.len(), 50);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claim_once_by_token_under_concurrency() {
    let (_dir, store) = open_temp().await;
    let store = Arc::new(store);
    let wf = WorkflowId::new();
    store
        .create_workflow(wf, Workflow::new("Race"), at(0))
        .await
        .expect("create workflow");
    let run_id = RunId::new();
    store
        .create_run(NewRun {
            id: run_id,
            workflow_id: wf,
            version_id: None,
            definition: Workflow::new("Race"),
            trigger_node: "start".into(),
            mode: RunMode::Manual,
            input: Vec::new(),
            target_node: None,
            reuse: BTreeMap::new(),
            parent: None,
            dedupe_key: None,
            created_at: at(1),
        })
        .await
        .expect("create run");

    let token_hash = TokenHash(vec![7u8; 32]);
    let suspension = Suspension {
        id: SuspensionId::new(),
        run_id,
        node_id: "wait".into(),
        kind: SuspendKind::Approval,
        token_hash: Some(token_hash.clone()),
        wake_at: None,
        page: json!({}),
        child_run_ids: Vec::new(),
        created_at: at(2),
        claimed_at: None,
        resume_data: None,
        cancelled_at: None,
    };
    store
        .create_suspension(
            suspension,
            StepRecord {
                node_id: "wait".into(),
                seq: 1,
                status: StepStatus::Waiting,
                attempts: 1,
                input: PortMap::new(),
                output: None,
                error: None,
                logs: Vec::new(),
                started_at: Some(at(2)),
                ended_at: None,
            },
        )
        .await
        .expect("create suspension");

    let tasks: Vec<_> = (0..50)
        .map(|_| {
            let store = Arc::clone(&store);
            let key = ClaimKey::Token(token_hash.clone());
            tokio::spawn(async move {
                store
                    .claim(&key, ResumeData::Submitted(json!({ "ok": true })), at(3))
                    .await
                    .expect("claim")
            })
        })
        .collect();

    let mut claimed = 0;
    let mut already = 0;
    for task in tasks {
        match task.await.expect("task") {
            ClaimOutcome::Claimed(_) => claimed += 1,
            ClaimOutcome::AlreadyClaimed => already += 1,
            other => panic!("unexpected claim outcome: {other:?}"),
        }
    }
    assert_eq!(claimed, 1);
    assert_eq!(already, 49);
}

#[tokio::test]
async fn data_survives_abrupt_drop_and_reopen() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("crash.db");
    let wf = WorkflowId::new();
    let run_id = RunId::new();

    {
        let store = SqliteStore::open(&path).await.expect("open");
        store
            .create_workflow(wf, Workflow::new("Durable"), at(0))
            .await
            .expect("create workflow");
        store
            .publish(ironpipe_core::store::Publish {
                workflow_id: wf,
                expected_revision: 1,
                version_id: VersionId::new(),
                name: "v1".into(),
                description: "initial".into(),
                triggers: vec![TriggerSpec {
                    node_id: "hook".into(),
                    kind: TriggerKind::Webhook,
                    method: Some("POST".into()),
                    path: Some("hello".into()),
                }],
                now: at(1),
            })
            .await
            .expect("publish");
        store
            .create_run(NewRun {
                id: run_id,
                workflow_id: wf,
                version_id: None,
                definition: Workflow::new("Durable"),
                trigger_node: "hook".into(),
                mode: RunMode::Published,
                input: Vec::new(),
                target_node: None,
                reuse: BTreeMap::new(),
                parent: None,
                dedupe_key: None,
                created_at: at(2),
            })
            .await
            .expect("create run");
        store
            .set_variable("persisted", json!("yes"))
            .await
            .expect("set var");
        // Intentionally drop without calling `close()`.
    }

    let reopened = SqliteStore::open(&path).await.expect("reopen");
    assert!(reopened.get_workflow(wf).await.expect("get wf").is_some());
    assert!(reopened.load_run(run_id).await.expect("load run").is_some());
    assert_eq!(
        reopened.get_variable("persisted").await.expect("get var"),
        Some(json!("yes"))
    );
}

#[tokio::test]
async fn refuses_database_from_newer_user_version() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("future.db");
    let store = SqliteStore::open(&path).await.expect("open");
    store.close().await;

    let url = format!("sqlite://{}", path.display());
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("connect raw");
    sqlx::query("PRAGMA user_version = 999")
        .execute(&pool)
        .await
        .expect("bump version");
    pool.close().await;

    let err = SqliteStore::open(&path)
        .await
        .expect_err("must refuse newer user_version");
    assert!(
        err.to_string().contains("newer version"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn refuses_database_from_newer_migration_version() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("future-mig.db");
    let store = SqliteStore::open(&path).await.expect("open");
    store.close().await;

    let url = format!("sqlite://{}", path.display());
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("connect raw");
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
         VALUES (99, 'future', 1, X'00', 1)",
    )
    .execute(&pool)
    .await
    .expect("insert fake migration");
    pool.close().await;

    let err = SqliteStore::open(&path)
        .await
        .expect_err("must refuse newer migration");
    assert!(
        err.to_string().contains("newer version"),
        "unexpected error: {err}"
    );
}

/// The workflow list query: the latest run must come from index lookups, not a scan.
const LIST_WITH_LAST_RUN: &str = "EXPLAIN QUERY PLAN \
    WITH page AS (SELECT id, updated_at FROM workflows WHERE archived = 0 \
    ORDER BY updated_at DESC, id DESC LIMIT 20 OFFSET 0) \
    SELECT page.*, last.last_run_id, last.last_run_status, last.last_run_started_at \
    FROM page LEFT JOIN (SELECT id AS last_run_id, status AS last_run_status, \
    started_at AS last_run_started_at FROM runs) AS last \
    ON last.last_run_id = (SELECT r.id FROM runs r WHERE r.workflow_id = page.id \
    ORDER BY r.created_at DESC, r.id DESC LIMIT 1) \
    ORDER BY updated_at DESC, id DESC";

#[tokio::test]
async fn query_plans_use_indexes() {
    let (_dir, store) = open_temp().await;
    let url = format!("sqlite://{}", store.path().display());
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("connect raw");

    let queries = [
        (
            "runs_created_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM runs ORDER BY created_at DESC, id DESC LIMIT 20",
        ),
        (
            "runs_workflow_created_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM runs WHERE workflow_id = 'a' ORDER BY created_at DESC, id DESC LIMIT 20",
        ),
        (
            "runs_status_created_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM runs WHERE status = 'failed' ORDER BY created_at DESC, id DESC LIMIT 20",
        ),
        (
            "runs_mode_created_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM runs WHERE mode = 'manual' ORDER BY created_at DESC, id DESC LIMIT 20",
        ),
        (
            "runs_trigger_created_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM runs WHERE trigger_node = 'start' ORDER BY created_at DESC, id DESC LIMIT 20",
        ),
        (
            "runs_parent_created_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM runs WHERE parent_run_id = 'p' ORDER BY created_at DESC, id DESC LIMIT 20",
        ),
        (
            "runs_status_created_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM runs WHERE status IN ('queued', 'running') ORDER BY created_at ASC, id ASC",
        ),
        (
            "runs_ended_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM runs WHERE ended_at IS NOT NULL AND ended_at < 100 ORDER BY ended_at ASC, id ASC LIMIT 50",
        ),
        (
            "workflows_updated_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM workflows WHERE archived = 0 ORDER BY updated_at DESC, id DESC LIMIT 20",
        ),
        (
            "workflows_created_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM workflows WHERE archived = 0 ORDER BY created_at DESC, id DESC LIMIT 20",
        ),
        (
            "workflows_name_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM workflows WHERE archived = 0 ORDER BY lower(name) ASC, id ASC LIMIT 20",
        ),
        (
            "active_triggers_lookup_idx",
            "EXPLAIN QUERY PLAN SELECT workflow_id FROM active_triggers WHERE kind = 'webhook' AND path = 'p' AND method = 'POST'",
        ),
        (
            "suspensions_due_idx",
            "EXPLAIN QUERY PLAN SELECT id FROM suspensions WHERE wake_at IS NOT NULL AND wake_at <= 100 AND claimed_at IS NULL AND cancelled_at IS NULL ORDER BY wake_at ASC, id ASC LIMIT 20",
        ),
        (
            "suspension_children_child_idx",
            "EXPLAIN QUERY PLAN SELECT suspension_id FROM suspension_children WHERE child_run_id = 'c'",
        ),
        (
            "chat_messages_session_idx",
            "EXPLAIN QUERY PLAN SELECT role, content, created_at FROM chat_messages WHERE workflow_id = 'w' AND session_id = 's' ORDER BY rowid DESC LIMIT 20",
        ),
        (
            "runs_workflow_created_idx (workflow_id=?)",
            LIST_WITH_LAST_RUN,
        ),
        (
            "SEARCH runs USING INDEX sqlite_autoindex_runs_1 (id=?)",
            LIST_WITH_LAST_RUN,
        ),
    ];

    for (expected_index, sql) in queries {
        let rows = sqlx::query(sql).fetch_all(&pool).await.expect(sql);
        let plan: Vec<String> = rows.iter().map(|r| r.get::<String, _>("detail")).collect();
        let joined = plan.join(" | ");
        assert!(
            joined.contains(expected_index),
            "expected plan for `{sql}` to use `{expected_index}`, got: {joined}"
        );
    }

    pool.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn online_backup_while_writes_are_running() {
    let (dir, store) = open_temp().await;
    let store = Arc::new(store);
    let wf = WorkflowId::new();
    store
        .create_workflow(wf, Workflow::new("Backup"), at(0))
        .await
        .expect("create workflow");

    let writer_store = Arc::clone(&store);
    let writer = tokio::spawn(async move {
        for i in 0..100 {
            writer_store
                .set_variable(&format!("v{i}"), json!(i))
                .await
                .expect("write var");
        }
    });

    let backup_path = dir.path().join("backup.db");
    store.backup(&backup_path).await.expect("online backup");
    writer.await.expect("writer task");

    let backup = SqliteStore::open(&backup_path).await.expect("open backup");
    assert!(backup.get_workflow(wf).await.expect("get wf").is_some());

    let url = format!("sqlite://{}", backup_path.display());
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("connect backup raw");
    let check: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&pool)
        .await
        .expect("integrity check");
    assert_eq!(check, "ok");
    pool.close().await;
}

#[tokio::test]
async fn backend_errors_never_leak_stored_values() {
    let (_dir, store) = open_temp().await;
    let secret = "SUPER_SECRET_VALUE_987654";

    let url = format!("sqlite://{}", store.path().display());
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("connect raw");
    sqlx::query("INSERT INTO variables (key, value) VALUES ('leaked', ?)")
        .bind(format!("not-json-{secret}"))
        .execute(&pool)
        .await
        .expect("insert corrupt row");
    pool.close().await;

    let err = store
        .get_variable("leaked")
        .await
        .expect_err("corrupt JSON must fail");
    assert!(matches!(err, StoreError::Backend(_)));
    assert!(
        !err.to_string().contains(secret),
        "error leaked stored value: {err}"
    );
}

#[tokio::test]
async fn schedule_fire_is_atomic_on_error() {
    let (_dir, store) = open_temp().await;
    let wf = WorkflowId::new();
    store
        .create_workflow(wf, Workflow::new("Sched"), at(0))
        .await
        .expect("create workflow");

    let bad_run = NewRun {
        id: RunId::new(),
        workflow_id: WorkflowId::new(),
        version_id: None,
        definition: Workflow::new("Sched"),
        trigger_node: "s".into(),
        mode: RunMode::Published,
        input: Vec::new(),
        target_node: None,
        reuse: BTreeMap::new(),
        parent: None,
        dedupe_key: None,
        created_at: at(10),
    };
    let err = store.fire(wf, "s", at(10), Some(bad_run)).await;
    assert!(matches!(err, Err(StoreError::NotFound { .. })));
    assert_eq!(store.last_fired(wf, "s").await.expect("last fired"), None);
}

#[tokio::test]
async fn owner_create_once_and_wal_mode_enabled() {
    let (_dir, store) = open_temp().await;
    let url = format!("sqlite://{}", store.path().display());
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("connect raw");
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&pool)
        .await
        .expect("journal mode");
    assert_eq!(mode.to_lowercase(), "wal");
    pool.close().await;

    assert!(store.owner().await.expect("owner").is_none());
}

#[tokio::test]
async fn upgrading_an_owner_without_a_profile_keeps_the_account() {
    let dir = tempfile::tempdir().expect("temp dir");
    let initial = dir.path().join("migrations");
    std::fs::create_dir(&initial).expect("migrations dir");
    std::fs::write(
        initial.join("0001_initial.sql"),
        include_str!("../migrations/0001_initial.sql"),
    )
    .expect("copy the first migration");
    let path = dir.path().join("ironpipe.db");
    let pool = SqlitePoolOptions::new()
        .connect(&format!("sqlite://{}?mode=rwc", path.display()))
        .await
        .expect("create database");
    sqlx::migrate::Migrator::new(initial.as_path())
        .await
        .expect("load migrations")
        .run(&pool)
        .await
        .expect("apply the first migration");
    sqlx::query("INSERT INTO owner (id, password_hash, created_at) VALUES (1, 'old-hash', 0)")
        .execute(&pool)
        .await
        .expect("insert an old owner");
    pool.close().await;

    let store = SqliteStore::open(&path).await.expect("upgrade");
    let owner = store.owner().await.expect("read").expect("owner");
    assert_eq!(owner.password_hash, "old-hash");
    assert_eq!((owner.full_name.as_str(), owner.email.as_str()), ("", ""));
    store
        .set_profile("Ada Lovelace".into(), "ada@example.com".into())
        .await
        .expect("set profile");
    store.close().await;

    let reopened = SqliteStore::open(&path).await.expect("reopen");
    let owner = reopened.owner().await.expect("read").expect("owner");
    assert_eq!(owner.full_name, "Ada Lovelace");
    assert_eq!(owner.email, "ada@example.com");
}
