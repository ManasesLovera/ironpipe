//! Routes of the `workflows` API area: drafts, versions, and publishing.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use ironpipe_core::{
    FORMAT_VERSION, Issue, NodeGroup, NodeRegistry, ParamField, ParamKind, ParseError,
    ValidationReport, VersionId, Workflow, WorkflowId,
    store::{
        Publish, StoreError, TriggerFilter, TriggerKind, TriggerSpec, VersionSummary,
        WorkflowFilter, WorkflowPage, WorkflowRecord, WorkflowSort, WorkflowVersion,
    },
    validate,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;

use crate::{
    error::{ApiError, ApiJson},
    state::AppState,
};

/// Rows per list page when the caller gives no `limit`.
const DEFAULT_LIMIT: u32 = 50;
/// Largest accepted `limit`.
const MAX_LIMIT: u32 = 200;
/// Page size when walking every workflow to collect trigger paths.
const SCAN_LIMIT: u32 = 500;
/// Longest accepted version name.
const MAX_VERSION_NAME: usize = 100;

static PUBLISH_CHANGES: OnceLock<broadcast::Sender<()>> = OnceLock::new();

fn publish_sender() -> &'static broadcast::Sender<()> {
    PUBLISH_CHANGES.get_or_init(|| broadcast::channel(64).0)
}

/// Subscribes to publish changes: publishing, unpublishing, and archiving any
/// workflow, so triggers and schedules reload without a restart.
#[allow(dead_code, reason = "services subscribe in tasks 20 to 25")]
pub(crate) fn subscribe_publish_changes() -> broadcast::Receiver<()> {
    publish_sender().subscribe()
}

fn notify_publish_changed() {
    // A send errors only when nobody is listening, which is fine.
    let _ = publish_sender().send(());
}

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/workflows", get(list).post(create))
        .route("/api/workflows/validate", post(validate_draft))
        .route("/api/workflows/import", post(import))
        .route("/api/workflows/{id}", get(read).put(save).delete(archive))
        .route("/api/workflows/{id}/duplicate", post(duplicate))
        .route("/api/workflows/{id}/export", get(export))
        .route("/api/workflows/{id}/publish", post(publish))
        .route("/api/workflows/{id}/unpublish", post(unpublish))
        .route("/api/workflows/{id}/versions", get(versions))
        .route(
            "/api/workflows/{id}/versions/{version}/restore",
            post(restore),
        )
}

/// A workflow record with its validation problems, as the editor expects.
#[derive(Debug, Serialize)]
struct WorkflowDetail {
    #[serde(flatten)]
    record: WorkflowRecord,
    problems: ValidationReport,
}

/// A workflow file with the credential types it needs.
#[derive(Debug, Serialize)]
struct ExportedWorkflow {
    #[serde(flatten)]
    draft: Workflow,
    required_credential_types: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ImportResult {
    workflow: WorkflowDetail,
    required_credential_types: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct CreateRequest {
    draft: Value,
}

#[derive(Debug, Deserialize)]
struct SaveRequest {
    revision: u64,
    draft: Value,
}

#[derive(Debug, Deserialize)]
struct ValidateRequest {
    draft: Value,
}

#[derive(Debug, Default, Deserialize)]
struct PublishRequest {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    revision: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct RestoreRequest {
    #[serde(default)]
    revision: Option<u64>,
}

fn detail(state: &AppState, record: WorkflowRecord) -> WorkflowDetail {
    let problems = validate(&record.draft, state.registry());
    WorkflowDetail { record, problems }
}

fn parse_workflow_id(raw: &str) -> Result<WorkflowId, ApiError> {
    raw.parse().map_err(|_| ApiError::not_found("workflow"))
}

fn parse_draft(value: Value) -> Result<Workflow, ApiError> {
    Workflow::from_value(value).map_err(parse_error)
}

fn parse_error(error: ParseError) -> ApiError {
    let path = if error.path == "." {
        String::new()
    } else {
        error.path
    };
    ApiError::validation(
        "The workflow does not have the expected shape.",
        vec![Issue {
            path,
            node_id: None,
            message: error.message,
        }],
    )
}

fn problems_message(count: usize) -> String {
    if count == 1 {
        "The workflow has 1 problem.".to_owned()
    } else {
        format!("The workflow has {count} problems.")
    }
}

async fn list(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<WorkflowPage>, ApiError> {
    let search = query
        .get("search")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let archived = match query.get("archived").map(String::as_str) {
        None | Some("") | Some("false") => false,
        Some("true") => true,
        Some(_) => {
            return Err(ApiError::malformed(
                "The archived filter must be true or false.",
            ));
        }
    };
    let sort = match query.get("sort").map(String::as_str) {
        None | Some("") | Some("updated") => WorkflowSort::Updated,
        Some("created") => WorkflowSort::Created,
        Some("name") => WorkflowSort::Name,
        Some(_) => {
            return Err(ApiError::malformed(
                "The sort must be updated, created, or name.",
            ));
        }
    };
    let offset = match query.get("offset").map(String::as_str) {
        None | Some("") => 0,
        Some(raw) => raw
            .parse::<u64>()
            .map_err(|_| ApiError::malformed("The offset must be a whole number of rows."))?,
    };
    let limit = match query.get("limit").map(String::as_str) {
        None | Some("") => DEFAULT_LIMIT,
        Some(raw) => raw.parse::<u32>().map_err(|_| {
            ApiError::malformed(format!("The limit must be from 1 to {MAX_LIMIT}."))
        })?,
    };
    if limit == 0 || limit > MAX_LIMIT {
        return Err(ApiError::malformed(format!(
            "The limit must be from 1 to {MAX_LIMIT}."
        )));
    }

    let filter = WorkflowFilter {
        search,
        archived,
        sort,
        offset,
        limit,
    };
    Ok(Json(state.store().list_workflows(&filter).await?))
}

async fn create(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<CreateRequest>,
) -> Result<(StatusCode, Json<WorkflowDetail>), ApiError> {
    let draft = parse_draft(request.draft)?;
    let record = state
        .store()
        .create_workflow(WorkflowId::new(), draft, state.clock().now())
        .await?;
    Ok((StatusCode::CREATED, Json(detail(&state, record))))
}

async fn read(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
) -> Result<Json<WorkflowDetail>, ApiError> {
    let id = parse_workflow_id(&raw_id)?;
    let record = state
        .store()
        .get_workflow(id)
        .await?
        .ok_or_else(|| ApiError::not_found("workflow"))?;
    Ok(Json(detail(&state, record)))
}

async fn save(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    ApiJson(request): ApiJson<SaveRequest>,
) -> Result<Json<WorkflowDetail>, ApiError> {
    let id = parse_workflow_id(&raw_id)?;
    let draft = parse_draft(request.draft)?;
    let record = state
        .store()
        .save_draft(id, request.revision, draft, state.clock().now())
        .await?;
    Ok(Json(detail(&state, record)))
}

async fn archive(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse_workflow_id(&raw_id)?;
    state
        .store()
        .set_archived(id, true, state.clock().now())
        .await?;
    notify_publish_changed();
    Ok(StatusCode::NO_CONTENT)
}

async fn duplicate(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
) -> Result<(StatusCode, Json<WorkflowDetail>), ApiError> {
    let id = parse_workflow_id(&raw_id)?;
    let source = state
        .store()
        .get_workflow(id)
        .await?
        .ok_or_else(|| ApiError::not_found("workflow"))?;
    let mut draft = source.draft;
    draft.name = format!("{} copy", draft.name);
    let mut used = used_trigger_keys(&state).await?;
    replace_conflicting_paths(&mut draft, state.registry(), &mut used);
    let record = state
        .store()
        .create_workflow(WorkflowId::new(), draft, state.clock().now())
        .await?;
    Ok((StatusCode::CREATED, Json(detail(&state, record))))
}

async fn export(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
) -> Result<Json<ExportedWorkflow>, ApiError> {
    let id = parse_workflow_id(&raw_id)?;
    let record = state
        .store()
        .get_workflow(id)
        .await?
        .ok_or_else(|| ApiError::not_found("workflow"))?;
    let required_credential_types = required_credential_types(&record.draft, state.registry());
    Ok(Json(ExportedWorkflow {
        draft: record.draft,
        required_credential_types,
    }))
}

async fn import(
    State(state): State<AppState>,
    ApiJson(mut file): ApiJson<Value>,
) -> Result<(StatusCode, Json<ImportResult>), ApiError> {
    if let Value::Object(object) = &mut file {
        object.remove("required_credential_types");
    }
    let mut draft = parse_draft(file)?;
    if draft.format != FORMAT_VERSION {
        return Err(ApiError::validation(
            "The file has 1 problem.",
            vec![Issue {
                path: "format".to_owned(),
                node_id: None,
                message: "This is not an ironpipe workflow file.".to_owned(),
            }],
        ));
    }
    let mut used = used_trigger_keys(&state).await?;
    replace_conflicting_paths(&mut draft, state.registry(), &mut used);
    let record = state
        .store()
        .create_workflow(WorkflowId::new(), draft, state.clock().now())
        .await?;
    let required_credential_types = required_credential_types(&record.draft, state.registry());
    Ok((
        StatusCode::CREATED,
        Json(ImportResult {
            workflow: detail(&state, record),
            required_credential_types,
        }),
    ))
}

async fn validate_draft(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<ValidateRequest>,
) -> Result<Json<ValidationReport>, ApiError> {
    let draft = parse_draft(request.draft)?;
    Ok(Json(validate(&draft, state.registry())))
}

async fn publish(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    ApiJson(request): ApiJson<PublishRequest>,
) -> Result<Json<VersionSummary>, ApiError> {
    let id = parse_workflow_id(&raw_id)?;
    let name = request.name.trim();
    if name.is_empty() {
        return Err(ApiError::field("name", "Enter a version name."));
    }
    if name.chars().count() > MAX_VERSION_NAME {
        return Err(ApiError::field(
            "name",
            format!("Use at most {MAX_VERSION_NAME} characters."),
        ));
    }

    let record = state
        .store()
        .get_workflow(id)
        .await?
        .ok_or_else(|| ApiError::not_found("workflow"))?;
    let report = validate(&record.draft, state.registry());
    if !report.is_ok() {
        return Err(ApiError::validation(
            problems_message(report.errors.len()),
            report.errors,
        ));
    }

    let triggers = trigger_specs(&record.draft, state.registry());
    let version = state
        .store()
        .publish(Publish {
            workflow_id: id,
            expected_revision: request.revision.unwrap_or(record.revision),
            version_id: VersionId::new(),
            name: name.to_owned(),
            description: request.description.trim().to_owned(),
            triggers,
            now: state.clock().now(),
        })
        .await?;
    notify_publish_changed();
    Ok(Json(version.summary))
}

async fn unpublish(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse_workflow_id(&raw_id)?;
    state.store().unpublish(id, state.clock().now()).await?;
    notify_publish_changed();
    Ok(StatusCode::NO_CONTENT)
}

async fn versions(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
) -> Result<Json<Vec<WorkflowVersion>>, ApiError> {
    let id = parse_workflow_id(&raw_id)?;
    if state.store().get_workflow(id).await?.is_none() {
        return Err(ApiError::not_found("workflow"));
    }
    Ok(Json(state.store().list_versions(id).await?))
}

async fn restore(
    State(state): State<AppState>,
    Path((raw_id, raw_version)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<WorkflowDetail>, ApiError> {
    let id = parse_workflow_id(&raw_id)?;
    let version_id: VersionId = raw_version
        .parse()
        .map_err(|_| ApiError::not_found("version"))?;
    let request: RestoreRequest = if body.is_empty() {
        RestoreRequest::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| {
            ApiError::malformed("The request body does not have the expected shape.")
        })?
    };
    let expected_revision = match request.revision {
        Some(revision) => revision,
        None => {
            state
                .store()
                .get_workflow(id)
                .await?
                .ok_or_else(|| ApiError::not_found("workflow"))?
                .revision
        }
    };
    let record = state
        .store()
        .restore_version(id, version_id, expected_revision, state.clock().now())
        .await?;
    Ok(Json(detail(&state, record)))
}

/// The kind of each trigger step type.
fn trigger_kind(node_type: &str) -> Option<TriggerKind> {
    match node_type {
        "trigger.manual" => Some(TriggerKind::Manual),
        "trigger.webhook" => Some(TriggerKind::Webhook),
        "trigger.schedule" => Some(TriggerKind::Schedule),
        "trigger.form" => Some(TriggerKind::Form),
        "trigger.chat" => Some(TriggerKind::Chat),
        "trigger.telegram" => Some(TriggerKind::Telegram),
        "trigger.workflow_call" => Some(TriggerKind::WorkflowCall),
        "trigger.error" => Some(TriggerKind::Error),
        _ => None,
    }
}

fn webhook_method(params: &Value) -> Option<String> {
    let raw = params
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("POST")
        .trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("ANY") {
        None
    } else {
        Some(raw.to_ascii_uppercase())
    }
}

fn trigger_path(params: &Value) -> Option<String> {
    params
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

/// The triggers a draft defines, as they become active on publish.
fn trigger_specs(draft: &Workflow, registry: &NodeRegistry) -> Vec<TriggerSpec> {
    let mut specs = Vec::new();
    for node in &draft.nodes {
        let Some(kind) = trigger_kind(&node.node_type) else {
            continue;
        };
        let Some(step) = registry.get(&node.node_type, node.type_version) else {
            continue;
        };
        if step.descriptor().group != NodeGroup::Trigger {
            continue;
        }
        let method = if kind == TriggerKind::Webhook {
            webhook_method(&node.params)
        } else {
            None
        };
        specs.push(TriggerSpec {
            node_id: node.id.clone(),
            kind,
            method,
            path: trigger_path(&node.params),
        });
    }
    specs
}

type TriggerKey = (TriggerKind, Option<String>, String);

fn trigger_key(spec: &TriggerSpec) -> Option<TriggerKey> {
    spec.path
        .as_ref()
        .map(|path| (spec.kind, spec.method.clone(), path.clone()))
}

/// Every trigger path already taken by an active trigger or by any draft.
async fn used_trigger_keys(state: &AppState) -> Result<HashSet<TriggerKey>, StoreError> {
    let store = state.store();
    let mut used = HashSet::new();
    for active in store
        .find_active_triggers(&TriggerFilter::default())
        .await?
    {
        if let Some(key) = trigger_key(&active.trigger) {
            used.insert(key);
        }
    }
    for archived in [false, true] {
        let mut offset = 0;
        loop {
            let page = store
                .list_workflows(&WorkflowFilter {
                    search: None,
                    archived,
                    sort: WorkflowSort::default(),
                    offset,
                    limit: SCAN_LIMIT,
                })
                .await?;
            for summary in &page.workflows {
                if let Some(record) = store.get_workflow(summary.id).await? {
                    for spec in trigger_specs(&record.draft, state.registry()) {
                        if let Some(key) = trigger_key(&spec) {
                            used.insert(key);
                        }
                    }
                }
            }
            offset = offset.saturating_add(page.workflows.len() as u64);
            if page.workflows.is_empty() || offset >= page.total {
                break;
            }
        }
    }
    Ok(used)
}

/// Replaces trigger paths that are already used with fresh random ones.
fn replace_conflicting_paths(
    draft: &mut Workflow,
    registry: &NodeRegistry,
    used: &mut HashSet<TriggerKey>,
) {
    for node in &mut draft.nodes {
        let Some(kind) = trigger_kind(&node.node_type) else {
            continue;
        };
        let Some(step) = registry.get(&node.node_type, node.type_version) else {
            continue;
        };
        if step.descriptor().group != NodeGroup::Trigger {
            continue;
        }
        let Some(current) = trigger_path(&node.params) else {
            continue;
        };
        let method = if kind == TriggerKind::Webhook {
            webhook_method(&node.params)
        } else {
            None
        };
        let key = (kind, method.clone(), current.clone());
        let replacement = if used.contains(&key) {
            loop {
                let candidate = ironpipe_nodes::random_trigger_path();
                let candidate_key = (kind, method.clone(), candidate.clone());
                if !used.contains(&candidate_key) {
                    used.insert(candidate_key);
                    break candidate;
                }
            }
        } else {
            used.insert(key);
            continue;
        };
        if let Some(object) = node.params.as_object_mut() {
            object.insert("path".to_owned(), Value::String(replacement));
        }
    }
}

/// The credential types referenced by the steps of a draft.
fn required_credential_types(draft: &Workflow, registry: &NodeRegistry) -> Vec<String> {
    let mut types = BTreeSet::new();
    for node in &draft.nodes {
        let Some(step) = registry.get(&node.node_type, node.type_version) else {
            continue;
        };
        collect_credential_types(&step.descriptor().params, &node.params, &mut types);
    }
    types.into_iter().collect()
}

fn collect_credential_types(fields: &[ParamField], params: &Value, types: &mut BTreeSet<String>) {
    let Some(object) = params.as_object() else {
        return;
    };
    for field in fields {
        if let Some(condition) = &field.show_when {
            let other = object.get(condition.key).or_else(|| {
                fields
                    .iter()
                    .find(|candidate| candidate.key == condition.key)
                    .map(|candidate| &candidate.default)
            });
            if !other.is_some_and(|value| condition.equals.contains(value)) {
                continue;
            }
        }
        let value = object.get(field.key).unwrap_or(&field.default);
        match &field.kind {
            ParamKind::Credential(credential_type) => {
                if value.as_str().is_some_and(|id| !id.trim().is_empty()) {
                    types.insert((*credential_type).to_owned());
                }
            }
            ParamKind::List(inner) => {
                if let Value::Array(entries) = value {
                    for entry in entries {
                        collect_credential_types(inner, entry, types);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_notification_reaches_subscribers() {
        let mut receiver = subscribe_publish_changes();
        notify_publish_changed();
        assert!(receiver.try_recv().is_ok());
    }
}
