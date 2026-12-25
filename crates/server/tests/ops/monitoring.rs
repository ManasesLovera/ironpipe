//! Metrics and logs stay off by default, are opt-in, and contain no workflow data
//! or secrets.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode, header::CONTENT_TYPE};
use ironpipe_core::{
    NodeSpec, RunStatus,
    store::{RunStore, SettingsStore},
    testkit::WorkflowBuilder,
};
use serde_json::json;

use crate::support::TestApp;

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl LogBuffer {
    fn contents(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

struct LogWriter(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LogWriter(Arc::clone(&self.0))
    }
}

#[tokio::test]
async fn metrics_are_off_by_default_and_never_expose_workflow_data_or_secrets() {
    let logs = LogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let app = TestApp::memory().await;
    let cookie = app.setup().await;

    let workflow_name = "Marker Workflow Alpha";
    let secret_value = "SECRET_MARKER_VALUE_123";
    let input_marker = "INPUT_MARKER_456";
    let workspace_value = "VARIABLE_MARKER_012";

    let credential = app
        .call(Method::POST, "/api/credentials")
        .session(&cookie)
        .json(json!({
            "name": "Bearer credential",
            "type": "bearer",
            "data": { "token": secret_value }
        }))
        .send()
        .await;
    assert_eq!(
        credential.status,
        StatusCode::CREATED,
        "{}",
        credential.text
    );
    let credential_id = credential.json["id"].as_str().unwrap().to_owned();

    let variables = app
        .call(Method::PUT, "/api/variables")
        .session(&cookie)
        .json(json!({ "marker_key": workspace_value }))
        .send()
        .await;
    assert_eq!(variables.status, StatusCode::OK, "{}", variables.text);

    let workflow = WorkflowBuilder::new(workflow_name)
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(NodeSpec::new("set", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [
                { "path": "written", "type": "string", "value": secret_value },
                { "path": "copied", "type": "string", "value": "{{ $json.input_marker }}" }
            ]
        })))
        .edge("start", "set")
        .build();
    let workflow_id = app.create_workflow(&cookie, &workflow).await;
    let run_id = app
        .run_draft(
            &cookie,
            &workflow_id,
            json!({ "input_marker": input_marker }),
        )
        .await;

    let store = app.memory_store().clone();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let state = store.load_run(run_id).await.unwrap().unwrap();
        if state.run.status.is_terminal() {
            assert_eq!(state.run.status, RunStatus::Success);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "run did not finish");
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let _detail = app.run_detail(&cookie, run_id).await;
    let step_data = app
        .call(Method::GET, &format!("/api/runs/{run_id}/steps/set/data"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(step_data.status, StatusCode::OK, "{}", step_data.text);
    assert!(step_data.text.contains(secret_value));

    // Off by default.
    let disabled = app.call(Method::GET, "/metrics").send().await;
    assert_eq!(disabled.status, StatusCode::NOT_FOUND);
    assert!(!disabled.text.contains(workflow_name));

    // Opt in through the setting, no session required.
    store
        .set_settings(BTreeMap::from([(
            "metrics_enabled".to_owned(),
            json!(true),
        )]))
        .await
        .unwrap();
    let enabled = app.call(Method::GET, "/metrics").send().await;
    assert_eq!(enabled.status, StatusCode::OK);
    assert_eq!(
        enabled
            .headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("text/plain; version=0.0.4; charset=utf-8")
    );
    for expected in [
        "ironpipe_info{version=",
        "ironpipe_uptime_seconds",
        "ironpipe_database_bytes",
        "ironpipe_run_retention_days 30",
        "ironpipe_max_concurrent_runs 20",
        "ironpipe_runs{status=\"success\"} 1",
        "ironpipe_retention_deleted_total",
    ] {
        assert!(
            enabled.text.contains(expected),
            "missing {expected}: {}",
            enabled.text
        );
    }

    let forbidden = [
        workflow_name,
        secret_value,
        input_marker,
        workspace_value,
        &run_id.to_string(),
        &workflow_id,
        &credential_id,
    ];
    for marker in forbidden {
        assert!(
            !enabled.text.contains(marker),
            "metrics leaked {marker:?}: {}",
            enabled.text
        );
        assert!(
            !logs.contents().contains(marker),
            "logs leaked {marker:?}: {}",
            logs.contents()
        );
    }

    // Turning the setting off hides the route again.
    store
        .set_settings(BTreeMap::from([(
            "metrics_enabled".to_owned(),
            json!(false),
        )]))
        .await
        .unwrap();
    let disabled = app.call(Method::GET, "/metrics").send().await;
    assert_eq!(disabled.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn failed_requests_and_run_errors_do_not_log_workflow_data_or_secrets() {
    let logs = LogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let workflow_name = "Failing Marker Workflow";
    let input_marker = "FAILED_INPUT_MARKER";
    let workflow = WorkflowBuilder::new(workflow_name)
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(NodeSpec::new("stop", "logic.stop").with_params(json!({ "message": "boom" })))
        .edge("start", "stop")
        .build();
    let workflow_id = app.create_workflow(&cookie, &workflow).await;
    let run_id = app
        .run_draft(&cookie, &workflow_id, json!({ "note": input_marker }))
        .await;
    let store = app.memory_store().clone();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let state = store.load_run(run_id).await.unwrap().unwrap();
        if state.run.status.is_terminal() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "run did not finish");
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let detail = app.run_detail(&cookie, run_id).await;
    assert!(detail.to_string().contains(workflow_name));

    // A request that fails validation logs nothing with the submitted content.
    let invalid = app
        .call(Method::POST, "/api/workflows")
        .session(&cookie)
        .json(json!({ "draft": { "format": 1, "name": input_marker, "settings": {}, "nodes": [], "edges": [] } }))
        .send()
        .await;
    assert_eq!(invalid.status, StatusCode::CREATED, "{}", invalid.text);
    let invalid_id = invalid.json["id"].as_str().unwrap().to_owned();
    let rejected = app
        .call(
            Method::POST,
            &format!("/api/workflows/{invalid_id}/publish"),
        )
        .session(&cookie)
        .json(json!({ "name": input_marker, "description": input_marker }))
        .send()
        .await;
    assert_eq!(
        rejected.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        rejected.text
    );

    for marker in [workflow_name, input_marker] {
        assert!(
            !logs.contents().contains(marker),
            "logs leaked {marker:?}: {}",
            logs.contents()
        );
    }
}
