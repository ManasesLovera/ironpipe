//! Utility routes: expression preview and cURL import.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::{Json, Router, extract::State, routing::post};
use chrono::Utc;
use chrono_tz::Tz;
use ironpipe_core::{
    Item, JsonMap, RunId, RunMode, Scope, ScopeRun, ScopeWorkflow, StepData, WorkflowId,
    store::RunState,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    error::{ApiError, ApiJson},
    state::AppState,
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/expressions/preview", post(preview_expression))
        .route("/api/import/curl", post(import_curl_command))
}

#[derive(Debug, Default, Deserialize)]
struct ExpressionPreviewRequest {
    #[serde(default)]
    expression: String,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    node_id: Option<String>,
    #[serde(default)]
    item_index: Option<usize>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum ExpressionPreview {
    Value { ok: bool, value: Value },
    Error { ok: bool, message: String },
}

async fn preview_expression(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<ExpressionPreviewRequest>,
) -> Result<Json<ExpressionPreview>, ApiError> {
    let loaded = match request.run_id.as_deref() {
        Some(raw) => {
            let run_id: RunId = raw.parse().map_err(|_| ApiError::not_found("run"))?;
            Some(
                state
                    .store()
                    .load_run(run_id)
                    .await?
                    .ok_or_else(|| ApiError::not_found("run"))?,
            )
        }
        None => None,
    };
    let vars: JsonMap = state.store().list_variables().await?.into_iter().collect();
    let scope = build_scope(
        &state,
        loaded.as_ref(),
        request.node_id.as_deref(),
        request.item_index.unwrap_or(0),
        vars,
    )
    .await?;
    let template = Value::String(request.expression);
    let response = match state.script().resolve(&template, &scope).await {
        Ok(value) => ExpressionPreview::Value { ok: true, value },
        Err(error) => ExpressionPreview::Error {
            ok: false,
            message: error.to_string(),
        },
    };
    Ok(Json(response))
}

async fn build_scope(
    state: &AppState,
    loaded: Option<&RunState>,
    node_id: Option<&str>,
    index: usize,
    vars: JsonMap,
) -> Result<Scope, ApiError> {
    let now = state.clock().now();
    let (items, steps, run, workflow, now_in_zone) = match loaded {
        Some(stored) => {
            let record = &stored.run;
            let stored_run = &record.run;
            let definition = &stored_run.definition;
            let tz = definition
                .settings
                .timezone
                .parse::<Tz>()
                .unwrap_or(Tz::UTC);
            let started_at = record
                .started_at
                .unwrap_or(stored_run.created_at)
                .with_timezone(&Utc)
                .fixed_offset();
            let mut steps = BTreeMap::new();
            for step in &stored.steps {
                if let Some(output) = &step.output {
                    let items: Vec<Item> = output.values().flatten().cloned().collect();
                    steps.insert(
                        step.node_id.clone(),
                        StepData {
                            items: items.into(),
                        },
                    );
                }
            }
            let items = match node_id {
                Some(node) => {
                    if definition.node(node).is_none() {
                        let message = format!("The step {node} is not in this run's workflow.");
                        return Err(ApiError::validation(
                            message.clone(),
                            vec![ironpipe_core::Issue {
                                path: "node_id".to_owned(),
                                node_id: Some(node.to_owned()),
                                message,
                            }],
                        ));
                    }
                    stored
                        .steps
                        .iter()
                        .find(|step| step.node_id == node)
                        .map(|step| step.input.values().flatten().cloned().collect::<Vec<_>>())
                        .unwrap_or_default()
                }
                None => stored_run.input.clone(),
            };
            (
                items,
                steps,
                ScopeRun {
                    id: stored_run.id,
                    mode: stored_run.mode,
                    started_at,
                },
                ScopeWorkflow {
                    id: stored_run.workflow_id,
                    name: definition.name.clone(),
                },
                now.with_timezone(&tz).fixed_offset(),
            )
        }
        None => {
            let timezone = state.timezone().await?;
            let tz = timezone.parse::<Tz>().unwrap_or(Tz::UTC);
            (
                Vec::new(),
                BTreeMap::new(),
                ScopeRun {
                    id: RunId(uuid::Uuid::nil()),
                    mode: RunMode::Manual,
                    started_at: now.fixed_offset(),
                },
                ScopeWorkflow {
                    id: WorkflowId(uuid::Uuid::nil()),
                    name: String::new(),
                },
                now.with_timezone(&tz).fixed_offset(),
            )
        }
    };
    Ok(Scope {
        items: items.into(),
        index,
        steps: Arc::new(steps),
        run,
        workflow,
        vars: Arc::new(vars),
        now: now_in_zone,
        cancel: ironpipe_core::CancellationToken::new(),
    })
}

#[derive(Debug, Default, Deserialize)]
struct CurlImportRequest {
    #[serde(default)]
    command: String,
}

#[derive(Debug, Serialize)]
struct CurlImportResponse {
    params: Value,
}

async fn import_curl_command(
    ApiJson(request): ApiJson<CurlImportRequest>,
) -> Result<Json<CurlImportResponse>, ApiError> {
    match ironpipe_nodes::import_curl(&request.command) {
        Ok(params) => Ok(Json(CurlImportResponse { params })),
        Err(error) => Err(ApiError::validation(
            error.message.clone(),
            vec![ironpipe_core::Issue {
                path: "command".to_owned(),
                node_id: None,
                message: error.message,
            }],
        )),
    }
}
