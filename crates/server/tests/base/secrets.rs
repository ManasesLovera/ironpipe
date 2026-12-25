use std::collections::BTreeMap;
use std::sync::Arc;

use axum::http::{Method, StatusCode};
use chrono::Utc;
use ironpipe_core::store::{
    CredentialMeta, CredentialStore, EncryptedBlob, Store, StoredCredential,
};
use ironpipe_core::{CredentialError, CredentialId, CredentialResolver};
use ironpipe_server::{
    AppState, ConfigOverrides, OpenOptions, ResetPasswordError, SecretService, SecretsError,
    StartupError, reset_password,
};
use ironpipe_store::SqliteStore;
use serde_json::json;
use tempfile::tempdir;

use crate::support::{TEST_KEY, TestApp, config_from, db_path, expect_file_mode, key_path};

const PASSWORD: &str = "correct horse battery";

fn stored(id: CredentialId, blob: EncryptedBlob) -> StoredCredential {
    let now = Utc::now();
    StoredCredential {
        meta: CredentialMeta {
            id,
            name: format!("credential {id}"),
            credential_type: "bearer".to_owned(),
            created_at: now,
            updated_at: now,
        },
        blob,
    }
}

fn fields(value: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("token".to_owned(), value.to_owned())])
}

async fn open_service(
    store: &Arc<SqliteStore>,
    dir: &std::path::Path,
    env_key: Option<String>,
) -> Result<SecretService, SecretsError> {
    let store: Arc<dyn Store> = store.clone();
    SecretService::open(store, dir, env_key).await
}

async fn reopen(app: &TestApp, env_key: Option<&str>) -> Result<AppState, StartupError> {
    AppState::open_with(
        app.config.clone(),
        OpenOptions {
            clock: Some(app.clock.clone()),
            env_key: env_key.map(str::to_owned),
            store: None,
        },
    )
    .await
}

#[tokio::test]
async fn database_key_and_directory_have_private_permissions() {
    let app = TestApp::sqlite(ConfigOverrides::default(), None)
        .await
        .unwrap();
    let data_dir = app.config.data_dir.clone();
    expect_file_mode(&data_dir, 0o700);
    expect_file_mode(&db_path(&data_dir), 0o600);
    expect_file_mode(&key_path(&data_dir), 0o600);
    let key_text = std::fs::read_to_string(key_path(&data_dir)).unwrap();
    assert_eq!(key_text.trim().len(), 64);
    assert!(key_text.trim().bytes().all(|byte| byte.is_ascii_hexdigit()));
    for suffix in ["-wal", "-shm"] {
        let sidecar = data_dir.join(format!("ironpipe.db{suffix}"));
        if sidecar.exists() {
            expect_file_mode(&sidecar, 0o600);
        }
    }
}

#[tokio::test]
async fn environment_key_needs_no_key_file_and_must_match() {
    let app = TestApp::sqlite(ConfigOverrides::default(), Some(TEST_KEY))
        .await
        .unwrap();
    assert!(!key_path(&app.config.data_dir).exists());
    assert!(
        reopen(&app, Some(TEST_KEY)).await.is_ok(),
        "the same environment key keeps working"
    );

    let error = reopen(&app, Some(&"ff".repeat(32))).await.unwrap_err();
    assert!(
        matches!(
            error,
            StartupError::Secrets(SecretsError::KeyMismatch { .. })
        ),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(
        message.contains("does not match this database"),
        "{message}"
    );
    assert!(message.contains("IRONPIPE_KEY"), "{message}");
    assert!(message.contains("key file"), "{message}");

    // The failed start changed nothing.
    assert!(reopen(&app, Some(TEST_KEY)).await.is_ok());
}

#[tokio::test]
async fn key_file_mismatch_and_missing_key_refuse_to_start() {
    let app = TestApp::sqlite(ConfigOverrides::default(), None)
        .await
        .unwrap();
    let key_path = key_path(&app.config.data_dir);
    let key_text = std::fs::read_to_string(&key_path).unwrap();
    assert_eq!(key_text.trim().len(), 64);

    let wrong = reopen(&app, Some(TEST_KEY)).await.unwrap_err();
    assert!(
        matches!(
            wrong,
            StartupError::Secrets(SecretsError::KeyMismatch { .. })
        ),
        "{wrong:?}"
    );
    assert!(wrong.to_string().contains("does not match this database"));

    // The key file was not overwritten by the refused start.
    assert_eq!(std::fs::read_to_string(&key_path).unwrap(), key_text);

    std::fs::remove_file(&key_path).unwrap();
    let missing = reopen(&app, None).await.unwrap_err();
    assert!(
        matches!(
            missing,
            StartupError::Secrets(SecretsError::KeyMissing { .. })
        ),
        "{missing:?}"
    );
    let message = missing.to_string();
    assert!(message.contains("not available"), "{message}");
    assert!(message.contains("IRONPIPE_KEY"), "{message}");

    // With the key restored, the server starts again.
    std::fs::write(&key_path, &key_text).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(reopen(&app, None).await.is_ok());
}

#[tokio::test]
async fn key_file_with_open_permissions_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempdir().unwrap();
    let key_path = key_path(dir.path());
    std::fs::write(&key_path, format!("{TEST_KEY}\n")).unwrap();
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let config = config_from(dir.path(), ConfigOverrides::default());

    let error = AppState::open_with(
        config.clone(),
        OpenOptions {
            clock: None,
            env_key: None,
            store: None,
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            error,
            StartupError::Secrets(SecretsError::UnsafeKeyFile { .. })
        ),
        "{error:?}"
    );
    assert!(error.to_string().contains("chmod 600"), "{error}");

    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        AppState::open_with(
            config,
            OpenOptions {
                clock: None,
                env_key: None,
                store: None,
            },
        )
        .await
        .is_ok()
    );
}

#[tokio::test]
async fn env_key_accepts_hex_and_base64() {
    for key in [TEST_KEY.to_owned(), {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(hex_decode(TEST_KEY))
    }] {
        let dir = tempdir().unwrap();
        let store = Arc::new(
            SqliteStore::open(dir.path().join("ironpipe.db"))
                .await
                .unwrap(),
        );
        let service = open_service(&store, dir.path(), Some(key)).await.unwrap();
        let id = CredentialId::new();
        let blob = service.encrypt_fields(id, &fields("secret")).unwrap();
        assert!(service.decrypt_fields(id, &blob).is_ok());
    }
}

fn hex_decode(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

#[tokio::test]
async fn swapping_two_encrypted_values_makes_decryption_fail() {
    let dir = tempdir().unwrap();
    let store = Arc::new(
        SqliteStore::open(dir.path().join("ironpipe.db"))
            .await
            .unwrap(),
    );
    let service = open_service(&store, dir.path(), Some(TEST_KEY.to_owned()))
        .await
        .unwrap();

    let first_id = CredentialId::new();
    let second_id = CredentialId::new();
    let first = service.encrypt_fields(first_id, &fields("first")).unwrap();
    let second = service
        .encrypt_fields(second_id, &fields("second"))
        .unwrap();
    store
        .create_credential(stored(first_id, first.clone()))
        .await
        .unwrap();
    store
        .create_credential(stored(second_id, second.clone()))
        .await
        .unwrap();

    assert_eq!(
        service.decrypt_fields(first_id, &first).unwrap()["token"].expose(),
        "first"
    );
    assert_eq!(
        service.decrypt_fields(second_id, &second).unwrap()["token"].expose(),
        "second"
    );
    assert_eq!(
        service
            .get(&first_id.to_string())
            .await
            .unwrap()
            .field("token"),
        Some("first")
    );

    // Swap the stored values between the two rows, as a database edit would.
    let mut first_row = store.get_credential(first_id).await.unwrap().unwrap();
    let mut second_row = store.get_credential(second_id).await.unwrap().unwrap();
    std::mem::swap(&mut first_row.blob, &mut second_row.blob);
    store.update_credential(first_row.clone()).await.unwrap();
    store.update_credential(second_row.clone()).await.unwrap();

    assert!(matches!(
        service.decrypt_fields(first_id, &first_row.blob),
        Err(SecretsError::Decrypt)
    ));
    assert!(matches!(
        service.decrypt_fields(second_id, &second_row.blob),
        Err(SecretsError::Decrypt)
    ));
    assert!(matches!(
        service.get(&first_id.to_string()).await,
        Err(CredentialError::Decrypt)
    ));
    assert!(matches!(
        service.get(&second_id.to_string()).await,
        Err(CredentialError::Decrypt)
    ));
    assert!(matches!(
        service.get("00000000-0000-7000-8000-000000000000").await,
        Err(CredentialError::NotFound(_))
    ));
    assert!(matches!(
        service.get("not-an-id").await,
        Err(CredentialError::NotFound(_))
    ));
}

#[tokio::test]
async fn rotating_the_key_reencrypts_credentials_and_replaces_the_key_file() {
    let dir = tempdir().unwrap();
    let store = Arc::new(
        SqliteStore::open(dir.path().join("ironpipe.db"))
            .await
            .unwrap(),
    );
    let service = open_service(&store, dir.path(), None).await.unwrap();
    let key_path = key_path(dir.path());
    let old_key = std::fs::read_to_string(&key_path).unwrap();

    let first_id = CredentialId::new();
    let second_id = CredentialId::new();
    let first = service.encrypt_fields(first_id, &fields("first")).unwrap();
    let second = service
        .encrypt_fields(second_id, &fields("second"))
        .unwrap();
    store
        .create_credential(stored(first_id, first))
        .await
        .unwrap();
    store
        .create_credential(stored(second_id, second))
        .await
        .unwrap();

    let rotated = service.rotate().await.unwrap();
    assert_eq!(rotated, 2);
    let new_key = std::fs::read_to_string(&key_path).unwrap();
    assert_ne!(new_key, old_key);
    expect_file_mode(&key_path, 0o600);

    let first_row = store.get_credential(first_id).await.unwrap().unwrap();
    let second_row = store.get_credential(second_id).await.unwrap().unwrap();
    assert_eq!(
        service.decrypt_fields(first_id, &first_row.blob).unwrap()["token"].expose(),
        "first"
    );
    assert_eq!(
        service.decrypt_fields(second_id, &second_row.blob).unwrap()["token"].expose(),
        "second"
    );

    // The new key file opens the database, the old key does not.
    let reopened = open_service(&store, dir.path(), None).await.unwrap();
    assert_eq!(
        reopened.decrypt_fields(first_id, &first_row.blob).unwrap()["token"].expose(),
        "first"
    );
    let stale = open_service(&store, dir.path(), Some(old_key.trim().to_owned()))
        .await
        .unwrap_err();
    assert!(
        matches!(stale, SecretsError::KeyMismatch { .. }),
        "{stale:?}"
    );
}

#[tokio::test]
async fn rotation_is_refused_when_the_key_comes_from_the_environment() {
    let dir = tempdir().unwrap();
    let store = Arc::new(
        SqliteStore::open(dir.path().join("ironpipe.db"))
            .await
            .unwrap(),
    );
    let service = open_service(&store, dir.path(), Some(TEST_KEY.to_owned()))
        .await
        .unwrap();
    let error = service.rotate().await.unwrap_err();
    assert!(
        matches!(error, SecretsError::RotationNeedsFile),
        "{error:?}"
    );
    assert!(error.to_string().contains("IRONPIPE_KEY"));
    assert!(!key_path(dir.path()).exists());
}

#[tokio::test]
async fn reset_password_changes_the_password_and_signs_out_sessions() {
    let app = TestApp::sqlite(ConfigOverrides::default(), None)
        .await
        .unwrap();
    let first = app.setup().await;
    let second = app.login(PASSWORD).await;

    reset_password(&app.config.db_path(), "a brand new password")
        .await
        .unwrap();

    for cookie in [&first, &second] {
        let response = app.call(Method::GET, "/api/me").cookie(cookie).send().await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    }
    let old_login = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": PASSWORD }))
        .send()
        .await;
    assert_eq!(old_login.status, StatusCode::UNAUTHORIZED);
    let new_login = app
        .call(Method::POST, "/api/login")
        .json(json!({ "password": "a brand new password" }))
        .send()
        .await;
    assert_eq!(new_login.status, StatusCode::OK, "{}", new_login.text);
}

#[tokio::test]
async fn reset_password_reports_missing_database_unset_owner_and_weak_passwords() {
    let app = TestApp::sqlite(ConfigOverrides::default(), None)
        .await
        .unwrap();
    let missing = app.config.data_dir.join("absent.db");
    let error = reset_password(&missing, "a new password")
        .await
        .unwrap_err();
    assert!(
        matches!(error, ResetPasswordError::DatabaseMissing { .. }),
        "{error:?}"
    );
    assert!(error.to_string().contains("no database found"));

    app.setup().await;
    let weak = reset_password(&app.config.db_path(), "short")
        .await
        .unwrap_err();
    assert!(
        matches!(weak, ResetPasswordError::InvalidPassword(_)),
        "{weak:?}"
    );
    assert!(weak.to_string().contains("at least 8"));

    let fresh_dir = tempdir().unwrap();
    let fresh = fresh_dir.path().join("ironpipe.db");
    let store = SqliteStore::open(&fresh).await.unwrap();
    store.close().await;
    let unset = reset_password(&fresh, "long enough password")
        .await
        .unwrap_err();
    assert!(matches!(unset, ResetPasswordError::NotSetUp), "{unset:?}");
}
