//! `ironpipe doctor` checks configuration, permissions, database health, key
//! match, and disk space without changing anything.

use std::path::Path;

use ironpipe_server::ops::doctor::{
    CheckStatus, LOW_DISK_FAIL_BYTES, LOW_DISK_WARNING_BYTES, configuration_error, diagnose,
    format_bytes,
};
use ironpipe_server::{Config, ConfigOverrides};

use crate::support::TestApp;

fn config_at(dir: &Path) -> Config {
    Config::load_sources(
        ConfigOverrides {
            data_dir: Some(dir.to_path_buf()),
            ..ConfigOverrides::default()
        },
        &|_| None,
        &dir.join("ironpipe.toml"),
        false,
    )
    .unwrap()
}

#[tokio::test]
async fn healthy_install_passes_every_check() {
    let app = TestApp::sqlite().await;
    let report = diagnose(&app.config).await;
    let names: Vec<&str> = report.checks.iter().map(|check| check.name).collect();
    assert_eq!(
        names,
        [
            "configuration",
            "permissions",
            "database",
            "key",
            "disk space"
        ]
    );
    assert_eq!(report.failures(), 0, "{:?}", report.checks);

    let status = |name: &str| {
        report
            .checks
            .iter()
            .find(|check| check.name == name)
            .unwrap()
            .status
    };
    assert_eq!(status("configuration"), CheckStatus::Ok);
    assert_eq!(status("permissions"), CheckStatus::Ok);
    assert_eq!(status("database"), CheckStatus::Ok);
    assert_eq!(status("key"), CheckStatus::Ok);
    assert_ne!(status("disk space"), CheckStatus::Failed);

    let detail = |name: &str| {
        &report
            .checks
            .iter()
            .find(|check| check.name == name)
            .unwrap()
            .detail
    };
    assert!(detail("configuration").contains("run_retention_days=30"));
    assert!(detail("configuration").contains(&app.config.data_dir.display().to_string()));
    assert!(detail("database").contains("integrity ok"));
    assert!(detail("key").contains("matches the database"));
    assert!(detail("disk space").contains("available"));
}

#[tokio::test]
async fn permissions_failures_name_the_file_and_fix() {
    let app = TestApp::sqlite().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(app.data_dir(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let report = diagnose(&app.config).await;
        let permissions = report
            .checks
            .iter()
            .find(|check| check.name == "permissions")
            .unwrap();
        assert_eq!(permissions.status, CheckStatus::Failed);
        assert!(
            permissions.detail.contains("chmod 700"),
            "{}",
            permissions.detail
        );
        std::fs::set_permissions(app.data_dir(), std::fs::Permissions::from_mode(0o700)).unwrap();

        std::fs::set_permissions(app.db_path(), std::fs::Permissions::from_mode(0o644)).unwrap();
        let report = diagnose(&app.config).await;
        let permissions = report
            .checks
            .iter()
            .find(|check| check.name == "permissions")
            .unwrap();
        assert_eq!(permissions.status, CheckStatus::Failed);
        assert!(
            permissions.detail.contains("chmod 600"),
            "{}",
            permissions.detail
        );
    }
    #[cfg(not(unix))]
    {
        let report = diagnose(&app.config).await;
        assert_eq!(report.failures(), 0);
    }
}

#[tokio::test]
async fn key_problems_are_reported_and_nothing_is_recreated() {
    let app = TestApp::sqlite().await;
    let key_path = app.key_path();
    let original_key = std::fs::read(&key_path).unwrap();

    let mismatch = format!("{}\n", "ff".repeat(32));
    std::fs::write(&key_path, &mismatch).unwrap();
    let report = diagnose(&app.config).await;
    let key = report
        .checks
        .iter()
        .find(|check| check.name == "key")
        .unwrap();
    assert_eq!(key.status, CheckStatus::Failed);
    assert!(key.detail.contains("does not match"), "{}", key.detail);
    assert!(!key.detail.contains("ffffffffffffffff"), "{}", key.detail);
    assert_eq!(std::fs::read(&key_path).unwrap(), mismatch.as_bytes());

    std::fs::remove_file(&key_path).unwrap();
    let report = diagnose(&app.config).await;
    let key = report
        .checks
        .iter()
        .find(|check| check.name == "key")
        .unwrap();
    assert_eq!(key.status, CheckStatus::Failed);
    assert!(key.detail.contains("IRONPIPE_KEY"), "{}", key.detail);
    assert!(!key_path.exists(), "doctor must not create a key file");

    std::fs::write(&key_path, original_key).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let report = diagnose(&app.config).await;
    assert_eq!(report.failures(), 0, "{:?}", report.checks);
}

#[tokio::test]
async fn database_problems_are_reported_without_creating_files() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let config = config_at(&data);

    let report = diagnose(&config).await;
    let database = report
        .checks
        .iter()
        .find(|check| check.name == "database")
        .unwrap();
    assert_eq!(database.status, CheckStatus::Failed);
    assert!(
        database.detail.contains("does not exist"),
        "{}",
        database.detail
    );
    let key = report
        .checks
        .iter()
        .find(|check| check.name == "key")
        .unwrap();
    assert_eq!(key.status, CheckStatus::Warning);
    assert!(
        !config.db_path().exists(),
        "doctor must not create a database"
    );

    std::fs::write(config.db_path(), b"not a sqlite file").unwrap();
    let report = diagnose(&config).await;
    let database = report
        .checks
        .iter()
        .find(|check| check.name == "database")
        .unwrap();
    assert_eq!(database.status, CheckStatus::Failed);
    assert!(
        database.detail.contains("could not read the database"),
        "{}",
        database.detail
    );
    assert_eq!(
        std::fs::read(config.db_path()).unwrap(),
        b"not a sqlite file"
    );
}

#[tokio::test]
async fn configuration_errors_and_byte_formatting() {
    let report = configuration_error("invalid configuration for listen".to_owned());
    assert_eq!(report.failures(), 1);
    assert_eq!(report.checks[0].name, "configuration");
    assert_eq!(report.checks[0].status, CheckStatus::Failed);

    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(2048), "2.0 KiB");
    assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MiB");
    assert_eq!(format_bytes(LOW_DISK_WARNING_BYTES), "512.0 MiB");
    assert_eq!(format_bytes(LOW_DISK_FAIL_BYTES), "32.0 MiB");
}
