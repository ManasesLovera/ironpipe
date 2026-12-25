//! Shared helpers for the error workflow and Run workflow tests.

#![allow(dead_code)]

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use axum::http::{Method, StatusCode};
use chrono::DateTime;
use ironpipe_core::{
    Clock, Item, JsonMap, NodeError, NodeSpec, RunError, RunId, RunMode, RunStatus, VersionId,
    Workflow, WorkflowId,
    store::{
        NewRun, Publish, RunFilter, RunState, RunStore, RunSummary, Store, TriggerKind,
        TriggerSpec, WorkflowStore,
    },
    testkit::WorkflowBuilder,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::support::{TEST_KEY, TestApp};

pub struct RunningServer {
    shutdown: ironpipe_core::CancellationToken,
    handle: JoinHandle<std::io::Result<()>>,
}

impl RunningServer {
    pub async fn stop(self) {
        self.shutdown.cancel();
        let result = self.handle.await.expect("server task");
        assert!(result.is_ok(), "server failed: {result:?}");
    }
}

/// Starts the server, including its background services, on a local listener.
pub async fn start_server(state: &ironpipe_server::AppState) -> RunningServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let shutdown = ironpipe_core::CancellationToken::new();
    let handle = tokio::spawn(ironpipe_server::run(
        state.clone(),
        listener,
        shutdown.clone(),
    ));
    RunningServer { shutdown, handle }
}

/// Opens a fresh application state over the same store and clock, as after a restart.
pub async fn restart_state(app: &TestApp) -> ironpipe_server::AppState {
    ironpipe_server::AppState::open_with(
        app.config.clone(),
        ironpipe_server::OpenOptions {
            clock: Some(app.clock.clone()),
            env_key: Some(TEST_KEY.to_owned()),
            store: Some(Arc::clone(&app.store) as Arc<dyn Store>),
        },
    )
    .await
    .unwrap()
}

pub fn main_input(items: Vec<Item>) -> ironpipe_core::PortMap {
    ironpipe_core::PortMap::from([(ironpipe_core::MAIN_PORT.to_owned(), items)])
}

pub fn item(value: Value) -> Item {
    Item::new(value.as_object().unwrap().clone())
}

pub fn map(value: Value) -> JsonMap {
    value.as_object().unwrap().clone()
}

/// A valid definition whose only trigger is manual; used as a seeded source workflow.
pub fn source_definition(name: &str, error_workflow: Option<WorkflowId>) -> Workflow {
    let mut workflow = WorkflowBuilder::new(name)
        .spec(NodeSpec::new("start", "trigger.manual"))
        .build();
    workflow.settings.error_workflow = error_workflow;
    workflow
}

/// A published workflow that starts at a workflow call trigger and adds `seen`.
pub fn echo_child_definition(name: &str) -> Workflow {
    WorkflowBuilder::new(name)
        .spec(NodeSpec::new("called", "trigger.workflow_call"))
        .spec(NodeSpec::new("remember", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [{ "path": "seen", "type": "json", "value": "{{ $json.id }}" }]
        })))
        .edge("called", "remember")
        .build()
}

/// A published workflow that calls an HTTP endpoint with each input item.
pub fn http_child_definition(name: &str, url: &str) -> Workflow {
    WorkflowBuilder::new(name)
        .spec(NodeSpec::new("called", "trigger.workflow_call"))
        .spec(NodeSpec::new("fetch", "action.http").with_params(json!({
            "method": "GET",
            "url": url,
        })))
        .edge("called", "fetch")
        .build()
}

/// A published workflow that fails in a step named `explode`.
pub fn failing_child_definition(name: &str) -> Workflow {
    WorkflowBuilder::new(name)
        .spec(NodeSpec::new("called", "trigger.workflow_call"))
        .spec(NodeSpec::new("explode", "logic.stop").with_params(json!({
            "message": "Child exploded.",
            "code": "child_boom",
        })))
        .edge("called", "explode")
        .build()
}

/// A published workflow without a workflow call trigger.
pub fn no_call_trigger_definition(name: &str) -> Workflow {
    WorkflowBuilder::new(name)
        .spec(NodeSpec::new("start", "trigger.manual"))
        .build()
}

/// A valid error workflow with a single Error trigger.
pub fn error_workflow_definition(name: &str) -> Workflow {
    WorkflowBuilder::new(name)
        .spec(NodeSpec::new("caught", "trigger.error"))
        .build()
}

/// An error workflow that fails itself, and may name itself as its error workflow.
pub fn failing_error_workflow_definition(
    name: &str,
    error_workflow: Option<WorkflowId>,
) -> Workflow {
    let mut workflow = WorkflowBuilder::new(name)
        .spec(NodeSpec::new("caught", "trigger.error"))
        .spec(NodeSpec::new("stop", "logic.stop").with_params(json!({
            "message": "The error workflow broke.",
            "code": "error_workflow_failed",
        })))
        .edge("caught", "stop")
        .build();
    workflow.settings.error_workflow = error_workflow;
    workflow
}

/// A workflow that runs another workflow from a manual trigger.
pub fn call_workflow_definition(
    name: &str,
    target: WorkflowId,
    mode: &str,
    wait: bool,
    concurrency: Option<u64>,
) -> Workflow {
    let mut params = json!({
        "workflow": target.to_string(),
        "mode": mode,
        "wait": wait,
    });
    if let Some(concurrency) = concurrency {
        params["concurrency"] = json!(concurrency);
    }
    WorkflowBuilder::new(name)
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(NodeSpec::new("call", "action.run_workflow").with_params(params))
        .edge("start", "call")
        .build()
}

/// Creates a workflow record with a fixed ID, without publishing it.
pub async fn create_draft(app: &TestApp, id: WorkflowId, workflow: Workflow) -> WorkflowId {
    app.store
        .create_workflow(id, workflow, app.clock.now())
        .await
        .unwrap();
    id
}

/// Creates and publishes a workflow with a fresh ID under the current clock.
pub async fn publish_new(app: &TestApp, workflow: Workflow) -> (WorkflowId, VersionId) {
    let id = WorkflowId::new();
    let version = publish_workflow(app, id, workflow).await;
    (id, version)
}

/// Creates a workflow record with a fixed ID and publishes it.
pub async fn publish_workflow(app: &TestApp, id: WorkflowId, workflow: Workflow) -> VersionId {
    let now = app.clock.now();
    let record = app
        .store
        .create_workflow(id, workflow.clone(), now)
        .await
        .unwrap();
    let triggers = triggers_for(&workflow);
    let version_id = VersionId::new();
    let version = app
        .store
        .publish(Publish {
            workflow_id: id,
            expected_revision: record.revision,
            version_id,
            name: "Version 1".to_owned(),
            description: String::new(),
            triggers,
            now,
        })
        .await
        .unwrap();
    version.summary.id
}

fn triggers_for(workflow: &Workflow) -> Vec<TriggerSpec> {
    workflow
        .nodes
        .iter()
        .filter_map(|spec| {
            let kind = match spec.node_type.as_str() {
                "trigger.manual" => TriggerKind::Manual,
                "trigger.webhook" => TriggerKind::Webhook,
                "trigger.schedule" => TriggerKind::Schedule,
                "trigger.form" => TriggerKind::Form,
                "trigger.chat" => TriggerKind::Chat,
                "trigger.telegram" => TriggerKind::Telegram,
                "trigger.workflow_call" => TriggerKind::WorkflowCall,
                "trigger.error" => TriggerKind::Error,
                _ => return None,
            };
            Some(TriggerSpec {
                node_id: spec.id.clone(),
                kind,
                method: None,
                path: None,
            })
        })
        .collect()
}

/// Stores a run in `status`, with an optional failure, without executing it.
pub async fn seed_run(
    app: &TestApp,
    workflow_id: WorkflowId,
    definition: Workflow,
    mode: RunMode,
    status: RunStatus,
    error: Option<RunError>,
) -> RunState {
    let now = app.clock.now();
    let run_id = RunId::new();
    app.store
        .create_run(NewRun {
            id: run_id,
            workflow_id,
            version_id: None,
            definition,
            trigger_node: "start".to_owned(),
            mode,
            input: Vec::new(),
            target_node: None,
            reuse: BTreeMap::new(),
            parent: None,
            dedupe_key: None,
            created_at: now,
        })
        .await
        .unwrap();
    if status != RunStatus::Queued {
        app.store
            .set_run_status(run_id, status, error, now)
            .await
            .unwrap();
    }
    app.store.load_run(run_id).await.unwrap().unwrap()
}

pub fn run_failure(node_id: &str, code: &str, message: &str) -> RunError {
    RunError {
        node_id: Some(node_id.to_owned()),
        error: NodeError::new(code, message),
    }
}

/// Seeds a published workflow and one failed run of it.
pub async fn seed_failed_published_run(
    app: &TestApp,
    name: &str,
    error_workflow: Option<WorkflowId>,
) -> (WorkflowId, RunState) {
    let definition = source_definition(name, error_workflow);
    let workflow_id = app.seed_workflow(definition.clone()).await;
    let state = seed_run(
        app,
        workflow_id,
        definition,
        RunMode::Published,
        RunStatus::Failed,
        Some(run_failure(
            "charge",
            "card_declined",
            "The card was declined.",
        )),
    )
    .await;
    (workflow_id, state)
}

pub async fn error_run_summaries(app: &TestApp) -> Vec<RunSummary> {
    let mut runs = Vec::new();
    let mut after = None;
    loop {
        let page = app
            .store
            .list_runs(&RunFilter {
                mode: Some(RunMode::Error),
                after,
                limit: 200,
                ..RunFilter::default()
            })
            .await
            .unwrap();
        runs.extend(page.runs);
        match page.next {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    runs
}

pub async fn wait_error_runs(app: &TestApp, at_least: usize) -> Vec<RunSummary> {
    for _ in 0..4000 {
        let runs = error_run_summaries(app).await;
        if runs.len() >= at_least {
            return runs;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("expected at least {at_least} error runs");
}

pub async fn wait_all_terminal(app: &TestApp, summaries: &[RunSummary]) -> Vec<RunState> {
    let mut states = Vec::with_capacity(summaries.len());
    for summary in summaries {
        states.push(app.wait_terminal(summary.id).await);
    }
    states
}

pub async fn start_manual(
    app: &TestApp,
    cookie: &str,
    workflow_id: WorkflowId,
    input: Vec<Item>,
) -> RunId {
    let response = app
        .call(Method::POST, &format!("/api/workflows/{workflow_id}/run"))
        .session(cookie)
        .json(json!({
            "input": input
                .into_iter()
                .map(|item| json!({ "json": item.json }))
                .collect::<Vec<_>>(),
        }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text);
    response.json["run_id"].as_str().unwrap().parse().unwrap()
}

pub async fn children_of(app: &TestApp, parent: RunId) -> Vec<RunSummary> {
    app.store
        .list_runs(&RunFilter {
            parent_run_id: Some(parent),
            limit: 200,
            ..RunFilter::default()
        })
        .await
        .unwrap()
        .runs
}

pub fn step_output(state: &RunState, node_id: &str) -> Vec<Item> {
    state
        .steps
        .iter()
        .find(|step| step.node_id == node_id)
        .and_then(|step| step.output.as_ref())
        .and_then(|ports| ports.get(ironpipe_core::MAIN_PORT))
        .cloned()
        .unwrap_or_default()
}

pub fn timestamp(value: &DateTime<chrono::Utc>) -> String {
    value.to_rfc3339()
}
