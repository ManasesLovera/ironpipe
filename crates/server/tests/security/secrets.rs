//! Secret handling: encryption at rest, redaction, and scans of the database,
//! logs, exports, and backups for known values.

use std::{
    io::Write,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};

use axum::http::{Method, StatusCode};
use serde_json::json;

use crate::support::{
    LocalServer, PASSWORD, TestApp, edge, http_params, node, webhook_params, workflow,
};

const SECRET_TOKEN: &str = "sentinel_bearer_9f8e7d6c5b4a3210";
const API_TOKEN_NAME: &str = "scan-token";

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl LogBuffer {
    fn contents(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
    }
}

struct LogWriter(Arc<Mutex<Vec<u8>>>);

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LogWriter(Arc::clone(&self.0))
    }
}

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn contains_bytes(haystack: &[u8], needle: &str) -> bool {
    let needle = needle.as_bytes();
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn read_all_files(dir: &Path) -> Vec<u8> {
    let mut all = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file()
                && let Ok(bytes) = std::fs::read(&path)
            {
                all.extend_from_slice(&bytes);
            }
        }
    }
    all
}

#[tokio::test]
async fn known_secrets_never_appear_in_database_logs_exports_or_backups() {
    let logs = LogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let app = TestApp::sqlite().await;
    let cookie = app.setup().await;
    let server = LocalServer::echo_auth().await;
    let credential = app
        .create_credential(
            &cookie,
            "Scan bearer",
            "bearer",
            json!({ "token": SECRET_TOKEN }),
        )
        .await;

    let http = http_params(
        &format!("{}/echo", server.url),
        json!({
            "auth_type": "bearer",
            "auth_bearer": credential,
            "timeout_ms": 3000,
        }),
    );
    let draft = |path: &str, mode: &str| {
        workflow(
            "Secret scan workflow",
            vec![
                node(
                    "hook",
                    "trigger.webhook",
                    webhook_params(path, json!({ "response_mode": mode })),
                ),
                node("fetch", "action.http", http.clone()),
            ],
            vec![edge("hook", "fetch")],
        )
    };

    // Immediate webhook and run detail.
    let workflow_id = app
        .create_workflow_and_publish(&cookie, draft("scan-hook", "immediate"))
        .await;
    let hook = app
        .call(Method::POST, "/hook/scan-hook")
        .json(json!({ "hello": "world" }))
        .send()
        .await;
    assert_eq!(hook.status, StatusCode::ACCEPTED, "{}", hook.text);
    let run_id: ironpipe_core::RunId = hook.json["run_id"].as_str().unwrap().parse().unwrap();
    let detail = app.wait_terminal(&cookie, run_id).await;
    assert_eq!(detail["status"], json!("success"), "{detail}");
    assert!(!detail.to_string().contains(SECRET_TOKEN));
    let step_data = app
        .call(Method::GET, &format!("/api/runs/{run_id}/steps/fetch/data"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(step_data.status, StatusCode::OK, "{}", step_data.text);
    assert!(!step_data.text.contains(SECRET_TOKEN), "{}", step_data.text);
    assert!(step_data.text.contains("[redacted]"), "{}", step_data.text);

    // Last-step webhook response is redacted too.
    app.create_workflow_and_publish(&cookie, draft("scan-last", "last_step"))
        .await;
    let last = app
        .call(Method::POST, "/hook/scan-last")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(last.status, StatusCode::OK, "{}", last.text);
    assert!(!last.text.contains(SECRET_TOKEN), "{}", last.text);
    assert!(last.text.contains("[redacted]"), "{}", last.text);

    // Exports and credential metadata never contain values.
    let export = app
        .call(Method::GET, &format!("/api/workflows/{workflow_id}/export"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(export.status, StatusCode::OK, "{}", export.text);
    assert!(!export.text.contains(SECRET_TOKEN), "{}", export.text);
    assert!(export.text.contains(&credential), "export must keep the ID");
    let list = app
        .call(Method::GET, "/api/credentials")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(!list.text.contains(SECRET_TOKEN));

    // Create a session, an API token, and confirm none are stored in plaintext.
    let token_response = app
        .call(Method::POST, "/api/tokens")
        .session(&cookie)
        .json(json!({ "name": API_TOKEN_NAME }))
        .send()
        .await;
    assert_eq!(token_response.status, StatusCode::CREATED);
    let api_token = token_response.json["value"].as_str().unwrap().to_owned();
    let me = app
        .call(Method::GET, "/api/me")
        .bearer(&api_token)
        .send()
        .await;
    assert_eq!(me.status, StatusCode::OK);

    let needles = [SECRET_TOKEN, &api_token, &cookie, PASSWORD];
    for needle in needles {
        let data = read_all_files(&app.dir);
        assert!(
            !contains_bytes(&data, needle),
            "the data directory contains a plaintext secret: {needle}"
        );
        assert!(
            !logs.contents().contains(needle),
            "the logs contain a plaintext secret: {needle}"
        );
    }
    let data = read_all_files(&app.dir);
    assert!(
        contains_bytes(&data, "$argon2id$"),
        "the owner password must be an Argon2id hash"
    );

    // Backups, with or without the key, never contain known secret values.
    for include_key in [false, true] {
        let dest = tempfile::tempdir().unwrap();
        let report =
            ironpipe_server::ops::backup::create_backup(&app.config, dest.path(), include_key)
                .await
                .unwrap();
        assert_eq!(report.key_included, include_key);
        let backup = read_all_files(dest.path());
        assert!(!backup.is_empty());
        for needle in [SECRET_TOKEN, &api_token, &cookie, PASSWORD] {
            assert!(
                !contains_bytes(&backup, needle),
                "a backup (include_key={include_key}) contains a plaintext secret: {needle}"
            );
        }
        assert!(
            contains_bytes(&backup, "$argon2id$"),
            "the backup should hold the hashed password"
        );
    }
}
