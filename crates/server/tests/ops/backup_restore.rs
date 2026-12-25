//! Backups taken during active runs restore to a working app, key inclusion is
//! opt-in, and restores refuse to overwrite without confirmation.

use std::path::Path;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use ironpipe_core::{
    RunStatus,
    store::{RunStore, WorkflowFilter, WorkflowStore},
};
use ironpipe_server::ops::OpsError;
use ironpipe_server::ops::backup::{INCLUDE_KEY_WARNING, create_backup, restore_backup};
use ironpipe_server::{Config, ConfigOverrides};
use ironpipe_store::SqliteStore;
use serde_json::json;

use crate::support::{HeldServer, TestApp, set_workflow, wait_workflow};

fn config_at(dir: &Path) -> Config {
    let missing = dir.join("ironpipe.toml");
    Config::load_sources(
        ConfigOverrides {
            data_dir: Some(dir.to_path_buf()),
            ..ConfigOverrides::default()
        },
        &|_| None,
        &missing,
        false,
    )
    .unwrap()
}

async fn wait_status(store: &SqliteStore, id: ironpipe_core::RunId, want: RunStatus) {
    for _ in 0..5000 {
        if let Some(state) = store.load_run(id).await.unwrap()
            && state.run.status == want
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("run {id} did not reach {want:?}");
}

async fn wait_terminal(store: &SqliteStore, id: ironpipe_core::RunId) -> RunStatus {
    for _ in 0..5000 {
        if let Some(state) = store.load_run(id).await.unwrap()
            && state.run.status.is_terminal()
        {
            return state.run.status;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("run {id} did not finish");
}

#[tokio::test]
async fn backup_during_active_runs_restores_to_a_working_app() {
    let app = TestApp::sqlite().await;
    let cookie = app.setup().await;
    let seed = app.open_store().await;

    let ping = app
        .create_workflow(&cookie, &set_workflow("Ping workflow", "pong"))
        .await;
    let ping_run = app.run_draft(&cookie, &ping, json!({})).await;
    assert_eq!(wait_terminal(&seed, ping_run).await, RunStatus::Success);

    // A run suspended in a Wait step.
    let waiting = app
        .create_workflow(&cookie, &wait_workflow("Wait for backup", 60_000))
        .await;
    let waiting_run = app.run_draft(&cookie, &waiting, json!({})).await;
    wait_status(&seed, waiting_run, RunStatus::Waiting).await;

    // A run in the middle of an HTTP request.
    let mut held = HeldServer::start().await;
    let running = app
        .create_workflow(
            &cookie,
            &crate::support::http_workflow("Running at backup", &held.url),
        )
        .await;
    let running_run = app.run_draft(&cookie, &running, json!({})).await;
    held.wait_started().await;
    wait_status(&seed, running_run, RunStatus::Running).await;

    let backups = tempfile::tempdir().unwrap();
    let backup_dir = backups.path().join("with-key");
    let report = create_backup(&app.config, &backup_dir, true).await.unwrap();
    assert!(report.key_included);
    assert_eq!(
        report.key.as_deref(),
        Some(backup_dir.join("key").as_path())
    );
    assert!(report.bytes > 0);
    assert!(report.database.is_file());
    assert!(backup_dir.join("key").is_file());
    assert!(INCLUDE_KEY_WARNING.to_lowercase().contains("key"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let db_mode = std::fs::metadata(&report.database)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let key_mode = std::fs::metadata(backup_dir.join("key"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(db_mode, 0o600);
        assert_eq!(key_mode, 0o600);
    }

    // Without --include-key the snapshot has no key file.
    let no_key_dir = backups.path().join("without-key");
    let no_key = create_backup(&app.config, &no_key_dir, false)
        .await
        .unwrap();
    assert!(!no_key.key_included);
    assert!(no_key.key.is_none());
    assert!(!no_key_dir.join("key").exists());
    assert!(no_key_dir.join("ironpipe.db").is_file());

    // The active run keeps going after the snapshot.
    held.release();
    assert_eq!(wait_terminal(&seed, running_run).await, RunStatus::Success);

    // Restore into a fresh data directory, including the key.
    let fresh = tempfile::tempdir().unwrap();
    let fresh_config = config_at(&fresh.path().join("data"));
    let restored = restore_backup(&fresh_config, &backup_dir, false)
        .await
        .unwrap();
    assert!(!restored.replaced);
    assert!(restored.key_restored);
    assert!(restored.bytes > 0);

    let restored_app = TestApp::open_config(fresh_config.clone()).await;
    let restored_cookie = restored_app.login("correct horse battery").await;

    let workflows = restored_app
        .call(Method::GET, "/api/workflows")
        .cookie(&restored_cookie)
        .send()
        .await;
    assert_eq!(workflows.status, StatusCode::OK, "{}", workflows.text);
    assert!(
        workflows.text.contains("Ping workflow"),
        "{}",
        workflows.text
    );
    assert!(
        workflows.text.contains("Wait for backup"),
        "{}",
        workflows.text
    );

    // A run finishes normally on the restored app.
    let rerun = restored_app
        .run_draft(&restored_cookie, &ping, json!({}))
        .await;
    let restored_store = SqliteStore::open(fresh_config.db_path()).await.unwrap();
    assert_eq!(
        wait_terminal(&restored_store, rerun).await,
        RunStatus::Success
    );

    // The run that was waiting at backup time is still stored and resumes from its
    // timer.
    let waiting_detail = restored_app.run_detail(&restored_cookie, waiting_run).await;
    assert_eq!(waiting_detail["status"], json!("waiting"));

    let (shutdown, handle) = restored_app.start_server().await;
    restored_app.clock.advance(Duration::from_secs(61));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let detail = restored_app.run_detail(&restored_cookie, waiting_run).await;
        if detail["status"] == json!("success") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the restored waiting run did not resume: {detail}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("restored server stops")
        .unwrap()
        .unwrap();
    restored_store.close().await;
    seed.close().await;

    // Restoring a backup without the key into a new server refuses before writing.
    let fresh_without_key = tempfile::tempdir().unwrap();
    let missing_key_config = config_at(&fresh_without_key.path().join("data"));
    let error = restore_backup(&missing_key_config, &no_key_dir, false)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("encryption key"),
        "unexpected error: {error}"
    );
    assert!(!missing_key_config.db_path().exists());
}

#[tokio::test]
async fn backup_rejects_a_missing_database_and_a_non_empty_destination() {
    let dir = tempfile::tempdir().unwrap();
    let config = config_at(dir.path());
    let dest = dir.path().join("backup");
    let error = create_backup(&config, &dest, false).await.unwrap_err();
    assert!(error.to_string().contains("no database"), "{error}");
    assert!(!dest.exists());

    let app = TestApp::sqlite().await;
    let occupied = app.data_dir().join("occupied");
    std::fs::create_dir(&occupied).unwrap();
    std::fs::write(occupied.join("old.txt"), b"data").unwrap();
    let error = create_backup(&app.config, &occupied, false)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("not empty"), "{error}");
}

async fn workflow_names(store: &SqliteStore) -> Vec<String> {
    store
        .list_workflows(&WorkflowFilter {
            limit: 100,
            ..WorkflowFilter::default()
        })
        .await
        .unwrap()
        .workflows
        .into_iter()
        .map(|workflow| workflow.name)
        .collect()
}

#[tokio::test]
async fn restore_refuses_to_overwrite_existing_data_without_confirmation() {
    let mut app = TestApp::sqlite_shared().await;
    let cookie = app.setup().await;
    let _original = app
        .create_workflow(&cookie, &set_workflow("Original workflow", "one"))
        .await;

    let backups = tempfile::tempdir().unwrap();
    let backup_dir = backups.path().join("snapshot");
    // No key in the backup: the target's existing key is used and kept.
    let report = create_backup(&app.config, &backup_dir, false)
        .await
        .unwrap();
    assert!(!report.key_included);

    // Change the database after the backup.
    let _changed = app
        .create_workflow(&cookie, &set_workflow("Changed workflow", "two"))
        .await;

    let config = app.config.clone();
    let store = app.sqlite_store().clone();
    let _keep_dir = app.take_dir();
    drop(app);
    store.close().await;
    drop(store);

    let db_path = config.db_path();
    let before = std::fs::read(&db_path).unwrap();

    let error = restore_backup(&config, &backup_dir, false)
        .await
        .unwrap_err();
    match &error {
        OpsError::ConfirmationRequired { path } => assert_eq!(path, &db_path),
        other => panic!("expected a confirmation error, got {other:?}"),
    }
    assert_eq!(
        std::fs::read(&db_path).unwrap(),
        before,
        "a refused restore must not touch the database"
    );
    let check = SqliteStore::open(&db_path).await.unwrap();
    let names = workflow_names(&check).await;
    assert!(
        names.iter().any(|name| name == "Changed workflow"),
        "{names:?}"
    );
    assert!(
        names.iter().any(|name| name == "Original workflow"),
        "{names:?}"
    );
    check.close().await;
    let key_before = std::fs::read(config.key_path()).unwrap();

    // Confirmed restore puts the snapshot back and removes later changes.
    let restored = restore_backup(&config, &backup_dir, true).await.unwrap();
    assert!(restored.replaced);
    assert!(!restored.key_restored, "the existing key is kept");
    assert_eq!(std::fs::read(config.key_path()).unwrap(), key_before);

    let check = SqliteStore::open(&db_path).await.unwrap();
    let names = workflow_names(&check).await;
    assert_eq!(names, vec!["Original workflow".to_owned()]);
    check.close().await;

    // The restored directory opens as a working app and still accepts the owner
    // password.
    let reopened = TestApp::open_config(config).await;
    let cookie = reopened.login("correct horse battery").await;
    let workflows = reopened
        .call(Method::GET, "/api/workflows")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(workflows.status, StatusCode::OK, "{}", workflows.text);
    assert!(
        workflows.text.contains("Original workflow"),
        "{}",
        workflows.text
    );
    assert!(
        !workflows.text.contains("Changed workflow"),
        "{}",
        workflows.text
    );
}

#[tokio::test]
async fn restore_refuses_a_backup_whose_key_does_not_match_the_target() {
    let source_app = TestApp::sqlite_shared().await;
    let cookie = source_app.setup().await;
    let _original = source_app
        .create_workflow(&cookie, &set_workflow("Backup workflow", "one"))
        .await;
    let backups = tempfile::tempdir().unwrap();
    let backup_dir = backups.path().join("snapshot");
    create_backup(&source_app.config, &backup_dir, false)
        .await
        .unwrap();

    // A different server with its own key: the backup has no key and the target's
    // key does not match the backup database.
    let mut target_app = TestApp::sqlite_shared().await;
    let target_cookie = target_app.setup().await;
    let _other = target_app
        .create_workflow(&target_cookie, &set_workflow("Target workflow", "two"))
        .await;
    let config = target_app.config.clone();
    let store = target_app.sqlite_store().clone();
    let _keep_dir = target_app.take_dir();
    drop(target_app);
    store.close().await;
    drop(store);
    let db_before = std::fs::read(config.db_path()).unwrap();
    let key_before = std::fs::read(config.key_path()).unwrap();

    let error = restore_backup(&config, &backup_dir, true)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("does not match"),
        "expected a key mismatch, got {error}"
    );
    assert_eq!(std::fs::read(config.db_path()).unwrap(), db_before);
    assert_eq!(std::fs::read(config.key_path()).unwrap(), key_before);
}
