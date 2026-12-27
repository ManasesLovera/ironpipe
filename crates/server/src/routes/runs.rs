//! Routes for runs: manual draft runs, history, detail, control, and step data.

use std::collections::BTreeMap;

use axum::{
    Json, Router,
    extract::{Path, RawQuery, State},
    http::StatusCode,
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use ironpipe_core::{
    EngineError, Issue, Item, LogEntry, NodeGroup, PortMap, RunId, RunLauncher, RunMode,
    RunRequest, RunStatus, StepSummary, Workflow, WorkflowId,
    store::{
        RunCursor, RunFilter, RunPage, RunRecord, RunState, RunSummary, StepRecord, StoreError,
    },
};
use serde::{Deserialize, Serialize};

use crate::{
    error::{ApiError, ApiJson},
    state::AppState,
};

/// Most runs returned by one page.
const DEFAULT_RUN_LIMIT: u32 = 50;
/// Largest page of runs.
const MAX_RUN_LIMIT: u32 = 100;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/workflows/{id}/run", post(run_workflow))
        .route("/api/runs", get(list_runs))
        .route("/api/runs/{id}", get(get_run).delete(delete_run))
        .route("/api/runs/{id}/steps/{node}/data", get(get_step_data))
        .route("/api/runs/{id}/cancel", post(cancel_run))
        .route("/api/runs/{id}/retry", post(retry_run))
}

#[derive(Debug, Default, Deserialize)]
struct ManualRunRequest {
    #[serde(default)]
    trigger_node: Option<String>,
    #[serde(default)]
    input: Option<Vec<Item>>,
    #[serde(default)]
    target_node: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RetryRequest {
    version: RetryVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RetryVersion {
    Original,
    Current,
}

#[derive(Debug, Serialize)]
struct RunStarted {
    run_id: RunId,
}

#[derive(Debug, Serialize)]
struct RunDetail {
    #[serde(flatten)]
    summary: RunSummary,
    definition: Workflow,
    steps: Vec<RunStepView>,
}

#[derive(Debug, Serialize)]
struct RunStepView {
    #[serde(flatten)]
    summary: StepSummary,
    attempts: u32,
    logs: Vec<LogEntry>,
    started_at: Option<DateTime<Utc>>,
    ended_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
struct StepDataView {
    input: Option<PortMap>,
    output: Option<PortMap>,
}

/// The summary of a stored step, with the fields the API and event stream share.
pub(crate) fn step_summary(step: &StepRecord) -> StepSummary {
    StepSummary {
        node_id: step.node_id.clone(),
        seq: step.seq,
        status: step.status,
        item_counts: step
            .output
            .iter()
            .flat_map(|ports| {
                ports
                    .iter()
                    .map(|(port, items)| (port.clone(), items.len()))
            })
            .collect(),
        duration_ms: step_duration_ms(step),
        error: step.error.clone(),
    }
}

/// Summaries of every step of a run, in `seq` order.
pub(crate) fn step_summaries(state: &RunState) -> Vec<StepSummary> {
    let mut steps: Vec<&StepRecord> = state.steps.iter().collect();
    steps.sort_by_key(|step| step.seq);
    steps.into_iter().map(step_summary).collect()
}

fn step_duration_ms(step: &StepRecord) -> Option<u64> {
    let started = step.started_at?;
    let ended = step.ended_at?;
    let millis = (ended - started).num_milliseconds();
    Some(u64::try_from(millis.max(0)).unwrap_or(u64::MAX))
}

/// The list view of a stored run.
pub(crate) fn run_summary(state: &RunState) -> RunSummary {
    let record = &state.run;
    let run = &record.run;
    RunSummary {
        id: run.id,
        workflow_id: run.workflow_id,
        workflow_name: run.definition.name.clone(),
        version_id: run.version_id,
        trigger_node: run.trigger_node.clone(),
        mode: run.mode,
        status: record.status,
        parent_run_id: run.parent.as_ref().map(|parent| parent.run_id),
        error: record.error.clone(),
        created_at: run.created_at,
        started_at: record.started_at,
        ended_at: record.ended_at,
    }
}

fn parse_run_id(raw: &str) -> Result<RunId, ApiError> {
    raw.parse().map_err(|_| ApiError::not_found("run"))
}

fn parse_workflow_id(raw: &str) -> Result<WorkflowId, ApiError> {
    raw.parse().map_err(|_| ApiError::not_found("workflow"))
}

/// A single-field validation error whose top-level message names the problem.
fn field_error(path: &str, node_id: Option<&str>, message: impl Into<String>) -> ApiError {
    let message = message.into();
    ApiError::validation(
        message.clone(),
        vec![Issue {
            path: path.to_owned(),
            node_id: node_id.map(str::to_owned),
            message,
        }],
    )
}

fn engine_error(error: EngineError) -> ApiError {
    match error {
        EngineError::NotFound(_) => ApiError::not_found("run"),
        EngineError::Invalid { message, issues } => {
            if issues.is_empty() {
                let path = if message.contains("target") || message.contains("cannot be reached") {
                    "target_node"
                } else {
                    "trigger_node"
                };
                field_error(path, None, message)
            } else {
                ApiError::validation(message, issues)
            }
        }
        EngineError::Conflict(message) => ApiError::conflict("conflict", message),
        EngineError::ShuttingDown => ApiError::conflict(
            "engine_shutting_down",
            "The server is stopping and cannot start a run right now. Try again in a moment.",
        ),
        EngineError::Store(error) => error.into(),
        EngineError::Internal(detail) => ApiError::internal(detail),
    }
}

/// Picks the trigger to start a manual run at when the caller did not choose one.
///
/// A manual trigger is preferred; otherwise the first trigger of the workflow is used.
fn default_trigger(definition: &Workflow, state: &AppState) -> Option<String> {
    let mut first_trigger: Option<&str> = None;
    for spec in &definition.nodes {
        let Some(node) = state.registry().get(&spec.node_type, spec.type_version) else {
            continue;
        };
        if node.descriptor().group != NodeGroup::Trigger {
            continue;
        }
        if spec.node_type == "trigger.manual" {
            return Some(spec.id.clone());
        }
        if first_trigger.is_none() {
            first_trigger = Some(spec.id.as_str());
        }
    }
    first_trigger.map(str::to_owned)
}

fn validate_trigger(
    definition: &Workflow,
    state: &AppState,
    trigger_node: Option<String>,
) -> Result<String, ApiError> {
    match trigger_node {
        Some(id) => {
            let Some(spec) = definition.node(&id) else {
                return Err(field_error(
                    "trigger_node",
                    Some(&id),
                    format!("The step {id} does not exist."),
                ));
            };
            let Some(node) = state.registry().get(&spec.node_type, spec.type_version) else {
                return Err(field_error(
                    "trigger_node",
                    Some(&id),
                    format!("The step {id} has an unknown type."),
                ));
            };
            if node.descriptor().group != NodeGroup::Trigger {
                return Err(field_error(
                    "trigger_node",
                    Some(&id),
                    format!("The step {id} is not a trigger."),
                ));
            }
            Ok(id)
        }
        None => default_trigger(definition, state).ok_or_else(|| {
            ApiError::validation(
                "The workflow has no trigger to start it.",
                vec![Issue {
                    path: "trigger_node".to_owned(),
                    node_id: None,
                    message: "Add a trigger step before running the workflow.".to_owned(),
                }],
            )
        }),
    }
}

async fn run_workflow(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(request): ApiJson<ManualRunRequest>,
) -> Result<(StatusCode, Json<RunStarted>), ApiError> {
    let workflow_id = parse_workflow_id(&id)?;
    let record = state
        .store()
        .get_workflow(workflow_id)
        .await?
        .filter(|record| !record.archived)
        .ok_or_else(|| ApiError::not_found("workflow"))?;
    let definition = record.draft;

    let trigger_node = validate_trigger(&definition, &state, request.trigger_node)?;
    if let Some(target) = &request.target_node
        && definition.node(target).is_none()
    {
        return Err(field_error(
            "target_node",
            Some(target),
            format!("The step {target} does not exist."),
        ));
    }

    // A manual run always starts with an item; with none, every step would be skipped.
    let input = request
        .input
        .filter(|items| !items.is_empty())
        .unwrap_or_else(|| vec![Item::default()]);

    let run_id = RunId::new();
    let run_request = RunRequest {
        run_id,
        workflow_id,
        version_id: None,
        definition,
        trigger_node,
        mode: RunMode::Manual,
        input,
        target_node: request.target_node,
        reuse: BTreeMap::new(),
        parent: None,
        dedupe_key: None,
    };
    state
        .engine()
        .start(run_request)
        .await
        .map_err(engine_error)?;
    Ok((StatusCode::ACCEPTED, Json(RunStarted { run_id })))
}

#[derive(Debug, Default)]
struct RunQuery {
    workflow_id: Option<WorkflowId>,
    status: Option<RunStatus>,
    mode: Option<RunMode>,
    after_created_at: Option<DateTime<Utc>>,
    after_id: Option<RunId>,
    limit: Option<u32>,
}

fn parse_query(raw: Option<String>) -> Result<RunQuery, ApiError> {
    let mut query = RunQuery::default();
    for (key, value) in url::form_urlencoded::parse(raw.as_deref().unwrap_or("").as_bytes()) {
        if value.is_empty() {
            continue;
        }
        match key.as_ref() {
            "workflow_id" => {
                query.workflow_id = Some(value.parse().map_err(|_| {
                    ApiError::malformed("The workflow_id query parameter is not valid.")
                })?);
            }
            "status" => {
                query.status = Some(value.parse().map_err(|_| {
                    ApiError::malformed("The status query parameter is not valid.")
                })?);
            }
            "mode" => {
                query.mode =
                    Some(value.parse().map_err(|_| {
                        ApiError::malformed("The mode query parameter is not valid.")
                    })?);
            }
            "after_created_at" => {
                let parsed = DateTime::parse_from_rfc3339(&value)
                    .map_err(|_| {
                        ApiError::malformed(
                            "The after_created_at query parameter must be an RFC 3339 time.",
                        )
                    })?
                    .with_timezone(&Utc);
                query.after_created_at = Some(parsed);
            }
            "after_id" => {
                query.after_id = Some(value.parse().map_err(|_| {
                    ApiError::malformed("The after_id query parameter is not valid.")
                })?);
            }
            "limit" => {
                let limit: u32 = value.parse().map_err(|_| {
                    ApiError::malformed("The limit query parameter must be a whole number.")
                })?;
                if !(1..=MAX_RUN_LIMIT).contains(&limit) {
                    return Err(ApiError::malformed(format!(
                        "The limit query parameter must be between 1 and {MAX_RUN_LIMIT}."
                    )));
                }
                query.limit = Some(limit);
            }
            _ => {}
        }
    }
    if query.after_created_at.is_some() != query.after_id.is_some() {
        return Err(ApiError::malformed(
            "Send after_created_at and after_id together to read the next page.",
        ));
    }
    Ok(query)
}

async fn list_runs(
    State(state): State<AppState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<RunPage>, ApiError> {
    let query = parse_query(raw)?;
    let filter = RunFilter {
        workflow_id: query.workflow_id,
        statuses: query.status.into_iter().collect(),
        mode: query.mode,
        after: match (query.after_created_at, query.after_id) {
            (Some(created_at), Some(id)) => Some(RunCursor { created_at, id }),
            _ => None,
        },
        limit: query.limit.unwrap_or(DEFAULT_RUN_LIMIT),
        ..RunFilter::default()
    };
    let page = state.store().list_runs(&filter).await?;
    Ok(Json(page))
}

async fn get_run(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<RunDetail>, ApiError> {
    let run_id = parse_run_id(&id)?;
    let stored = state
        .store()
        .load_run(run_id)
        .await?
        .ok_or_else(|| ApiError::not_found("run"))?;
    let steps = stored
        .steps
        .iter()
        .map(|step| RunStepView {
            summary: step_summary(step),
            attempts: step.attempts,
            logs: step.logs.clone(),
            started_at: step.started_at,
            ended_at: step.ended_at,
        })
        .collect();
    Ok(Json(RunDetail {
        summary: run_summary(&stored),
        definition: stored.run.run.definition.clone(),
        steps,
    }))
}

async fn delete_run(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let run_id = parse_run_id(&id)?;
    match state.store().delete_run(run_id).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(StoreError::NotFound { .. }) => Err(ApiError::not_found("run")),
        Err(StoreError::Conflict(_)) => Err(ApiError::conflict(
            "run_active",
            "Cancel the run before you delete it.",
        )),
        Err(error) => Err(error.into()),
    }
}

async fn get_step_data(
    State(state): State<AppState>,
    Path((id, node)): Path<(String, String)>,
) -> Result<Json<StepDataView>, ApiError> {
    let run_id = parse_run_id(&id)?;
    let stored = state
        .store()
        .load_run(run_id)
        .await?
        .ok_or_else(|| ApiError::not_found("run"))?;
    let step = stored
        .steps
        .into_iter()
        .find(|step| step.node_id == node)
        .ok_or_else(|| ApiError::not_found("step"))?;
    Ok(Json(StepDataView {
        input: Some(step.input),
        output: step.output,
    }))
}

async fn cancel_run(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let run_id = parse_run_id(&id)?;
    state
        .engine()
        .cancel(run_id)
        .await
        .map_err(|error| match error {
            EngineError::NotFound(_) => ApiError::not_found("run"),
            EngineError::Conflict(message) => ApiError::conflict("conflict", message),
            other => engine_error(other),
        })?;
    Ok(StatusCode::NO_CONTENT)
}

async fn retry_run(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(request): ApiJson<RetryRequest>,
) -> Result<(StatusCode, Json<RunStarted>), ApiError> {
    let run_id = parse_run_id(&id)?;
    let original = state
        .store()
        .load_run(run_id)
        .await?
        .ok_or_else(|| ApiError::not_found("run"))?;
    if !original.run.status.is_terminal() {
        return Err(ApiError::conflict(
            "run_active",
            "Wait for the run to end before retrying it.",
        ));
    }

    let record: &RunRecord = &original.run;
    let stored_run = &record.run;
    let (definition, version_id) = match request.version {
        RetryVersion::Original => (stored_run.definition.clone(), stored_run.version_id),
        RetryVersion::Current => {
            let workflow = state
                .store()
                .get_workflow(stored_run.workflow_id)
                .await?
                .filter(|workflow| !workflow.archived)
                .ok_or_else(|| ApiError::not_found("workflow"))?;
            if stored_run.version_id.is_some() {
                let current_id = workflow.published_version_id.ok_or_else(|| {
                    ApiError::conflict(
                        "not_published",
                        "The workflow is not published. Retry with the original version, or publish it first.",
                    )
                })?;
                let version = state
                    .store()
                    .get_version(current_id)
                    .await?
                    .ok_or_else(|| ApiError::not_found("version"))?;
                (version.definition, Some(version.summary.id))
            } else {
                (workflow.draft, None)
            }
        }
    };

    let new_id = RunId::new();
    let run_request = RunRequest {
        run_id: new_id,
        workflow_id: stored_run.workflow_id,
        version_id,
        definition,
        trigger_node: stored_run.trigger_node.clone(),
        mode: RunMode::Manual,
        input: stored_run.input.clone(),
        target_node: stored_run.target_node.clone(),
        reuse: BTreeMap::new(),
        parent: None,
        dedupe_key: None,
    };
    state
        .engine()
        .start(run_request)
        .await
        .map_err(engine_error)?;
    Ok((StatusCode::ACCEPTED, Json(RunStarted { run_id: new_id })))
}
