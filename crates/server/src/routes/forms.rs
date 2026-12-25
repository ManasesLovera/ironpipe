//! Public form routes: server-rendered forms, validation, and follow-up pages.
//!
//! Successful submissions use a Post/Redirect/Get flow with a short-lived in-memory
//! receipt, so refreshing a browser page never starts a second run.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use tower_http::timeout::TimeoutLayer;

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{
        HeaderValue, StatusCode,
        header::{CACHE_CONTROL, LOCATION, RETRY_AFTER},
    },
    response::{IntoResponse, Response},
    routing::get,
};
use ironpipe_core::{
    Item, ResultFuture, RunEventKind, RunLauncher, RunMode, RunRequest, RunStatus, WorkflowId,
    broadcast,
};
use serde_json::Value;

use crate::{
    middleware::ClientIp,
    pages::{
        form::{self, FormConfig, FormEnding},
        layout::{Branding, csp_plain, html_response, render_page},
        limit, not_found,
        trigger::{self, ResolvedTrigger},
    },
    state::AppState,
};

/// Largest accepted form body.
const FORM_BODY_LIMIT: usize = 64 * 1024;
/// Submissions accepted per visitor, form, and window.
const FORM_SUBMIT_LIMIT: usize = 10;
/// Length of the submission window in seconds.
const FORM_SUBMIT_WINDOW_SECS: i64 = 60;
/// Most confirmation receipts kept in memory.
const MAX_RECEIPTS: usize = 2048;
/// Lifetime of a confirmation receipt.
const RECEIPT_TTL: Duration = Duration::from_secs(3600);
/// Longest time a form POST waits for its workflow before confirming receipt.
const WAIT_TIMEOUT: Duration = Duration::from_secs(30);
/// HTTP timeout for form pages and submissions.
const FORM_HTTP_TIMEOUT: Duration = Duration::from_secs(65);

fn receipts() -> &'static Mutex<HashMap<String, Receipt>> {
    static RECEIPTS: OnceLock<Mutex<HashMap<String, Receipt>>> = OnceLock::new();
    RECEIPTS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug, Clone)]
struct Receipt {
    workflow_id: WorkflowId,
    outcome: ReceiptOutcome,
    created: Instant,
}

#[derive(Debug, Clone)]
enum ReceiptOutcome {
    Confirmation(String),
    Output(String),
    Error {
        message: String,
        values: HashMap<String, String>,
    },
}

pub(crate) fn router() -> axum::Router<AppState> {
    axum::Router::new()
        .route("/form/{*path}", get(show_form).post(submit_form))
        .layer(DefaultBodyLimit::max(FORM_BODY_LIMIT))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            FORM_HTTP_TIMEOUT,
        ))
}

async fn show_form(
    State(state): State<AppState>,
    Path(raw_path): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let path = normalize_path(&raw_path);
    let resolved = match resolve_form(&state, &path).await {
        Ok(Some(resolved)) => resolved,
        Ok(None) => return not_found(&state).await,
        Err(response) => return response,
    };
    let config = FormConfig::parse(&resolved.params);
    let branding = Branding::load_or_default(&state).await;
    let heading = config.heading(&branding, &resolved.workflow_name);
    let action = form_action(&path);

    if let Some(token) = query.get("done") {
        return match receipt_for(token, resolved.workflow_id) {
            Some(ReceiptOutcome::Confirmation(message)) => {
                let body = form::render_confirmation(&heading, &message);
                form_page(&branding, &heading, &body, StatusCode::OK)
            }
            Some(ReceiptOutcome::Output(output)) => {
                let body = form::render_output(&heading, &output);
                form_page(&branding, &heading, &body, StatusCode::OK)
            }
            Some(ReceiptOutcome::Error { message, values }) => {
                let body = form::render_form(
                    &config,
                    &heading,
                    &action,
                    &values,
                    &BTreeMap::new(),
                    Some(&message),
                );
                form_page(&branding, &heading, &body, StatusCode::INTERNAL_SERVER_ERROR)
            }
            None => {
                crate::pages::error_page(
                    &state,
                    StatusCode::NOT_FOUND,
                    "Confirmation not found",
                    "Confirmation not found",
                    "This confirmation has expired or does not exist. Go back to the form to submit it again.",
                )
                .await
            }
        };
    }

    let mut values = HashMap::new();
    for field in &config.fields {
        if field.kind == form::FieldKind::Hidden {
            let value = query
                .get(&field.key)
                .cloned()
                .or_else(|| field.default_value.clone())
                .unwrap_or_default();
            values.insert(field.key.clone(), value);
        }
    }
    let body = form::render_form(&config, &heading, &action, &values, &BTreeMap::new(), None);
    form_page(&branding, &heading, &body, StatusCode::OK)
}

async fn submit_form(
    State(state): State<AppState>,
    Path(raw_path): Path<String>,
    client: ClientIp,
    body: Bytes,
) -> Response {
    let path = normalize_path(&raw_path);
    let resolved = match resolve_form(&state, &path).await {
        Ok(Some(resolved)) => resolved,
        Ok(None) => return not_found(&state).await,
        Err(response) => return response,
    };
    let config = FormConfig::parse(&resolved.params);
    let branding = Branding::load_or_default(&state).await;
    let heading = config.heading(&branding, &resolved.workflow_name);
    let action = form_action(&path);

    let mut submitted = HashMap::new();
    for (key, value) in url::form_urlencoded::parse(&body) {
        submitted.insert(key.into_owned(), value.into_owned());
    }

    let rate_key = format!(
        "form:{}:{}:{}",
        resolved.workflow_id,
        path,
        client.limiter_key()
    );
    if let Err(wait) = limit::check(
        &rate_key,
        FORM_SUBMIT_LIMIT,
        FORM_SUBMIT_WINDOW_SECS,
        state.clock().now(),
    ) {
        let values = field_values(&config, &submitted);
        let message = format!(
            "Too many submissions. Try again in {} seconds.",
            wait.max(1)
        );
        let body = form::render_form(
            &config,
            &heading,
            &action,
            &values,
            &BTreeMap::new(),
            Some(&message),
        );
        let mut response = form_page(&branding, &heading, &body, StatusCode::TOO_MANY_REQUESTS);
        if let Ok(value) = HeaderValue::from_str(&wait.max(1).to_string()) {
            response.headers_mut().insert(RETRY_AFTER, value);
        }
        return response;
    }

    if submitted
        .get(form::HONEYPOT_FIELD)
        .is_some_and(|value| !value.trim().is_empty())
    {
        let outcome = match &config.ending {
            FormEnding::Redirect(url) => {
                if let Some(response) = redirect_response(url) {
                    return response;
                }
                ReceiptOutcome::Confirmation(config.ending_message.clone())
            }
            FormEnding::Message | FormEnding::LastStepOutput => {
                ReceiptOutcome::Confirmation(config.ending_message.clone())
            }
        };
        let token = store_receipt(resolved.workflow_id, outcome);
        return receipt_redirect(&path, &token);
    }

    let validation = form::validate(&config, &submitted);
    if !validation.errors.is_empty() {
        let body = form::render_form(
            &config,
            &heading,
            &action,
            &validation.values,
            &validation.errors,
            None,
        );
        return form_page(&branding, &heading, &body, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let Some(item) = validation.item else {
        return crate::pages::error_page(
            &state,
            StatusCode::INTERNAL_SERVER_ERROR,
            &heading,
            &heading,
            "The form could not be submitted. Please try again later.",
        )
        .await;
    };

    let run_id = ironpipe_core::RunId::new();
    let request = RunRequest {
        run_id,
        workflow_id: resolved.workflow_id,
        version_id: Some(resolved.version_id),
        definition: runnable_definition(&resolved),
        trigger_node: resolved.node_id.clone(),
        mode: RunMode::Published,
        input: vec![Item::new(item)],
        target_node: None,
        reuse: BTreeMap::new(),
        parent: None,
        dedupe_key: None,
    };

    match &config.ending {
        FormEnding::Redirect(url) => {
            if let Err(error) = state.engine().start(request).await {
                tracing::error!(%error, "could not start a form run");
                let body = form::render_form(
                    &config,
                    &heading,
                    &action,
                    &validation.values,
                    &BTreeMap::new(),
                    Some("The form could not be submitted. Try again later."),
                );
                return form_page(
                    &branding,
                    &heading,
                    &body,
                    StatusCode::INTERNAL_SERVER_ERROR,
                );
            }
            if let Some(response) = redirect_response(url) {
                return response;
            }
            let token = store_receipt(
                resolved.workflow_id,
                ReceiptOutcome::Confirmation(config.ending_message.clone()),
            );
            receipt_redirect(&path, &token)
        }
        FormEnding::Message | FormEnding::LastStepOutput => {
            let receiver = state.engine().subscribe(run_id);
            let handle = match state.engine().start(request).await {
                Ok(handle) => handle,
                Err(error) => {
                    tracing::error!(%error, "could not start a form run");
                    let body = form::render_form(
                        &config,
                        &heading,
                        &action,
                        &validation.values,
                        &BTreeMap::new(),
                        Some("The form could not be submitted. Try again later."),
                    );
                    return form_page(
                        &branding,
                        &heading,
                        &body,
                        StatusCode::INTERNAL_SERVER_ERROR,
                    );
                }
            };
            let outcome = wait_for_run(receiver, handle.result).await;
            let receipt = match (&config.ending, outcome) {
                (FormEnding::Message, WaitOutcome::Success(_) | WaitOutcome::Waiting) => {
                    ReceiptOutcome::Confirmation(config.ending_message.clone())
                }
                (FormEnding::Message, WaitOutcome::Failed) => ReceiptOutcome::Error {
                    message: "The form could not be submitted. Please try again later.".to_owned(),
                    values: validation.values.clone(),
                },
                (FormEnding::Message, WaitOutcome::Timeout) => {
                    ReceiptOutcome::Confirmation(config.ending_message.clone())
                }
                (FormEnding::LastStepOutput, WaitOutcome::Success(result)) => {
                    ReceiptOutcome::Output(format_output(&result.output))
                }
                (FormEnding::LastStepOutput, WaitOutcome::Waiting) => {
                    match last_stored_output(&state, run_id).await {
                        Some(output) => ReceiptOutcome::Output(output),
                        None => ReceiptOutcome::Confirmation(config.ending_message.clone()),
                    }
                }
                (FormEnding::LastStepOutput, WaitOutcome::Failed) => ReceiptOutcome::Error {
                    message: "The form could not be submitted. Please try again later.".to_owned(),
                    values: validation.values.clone(),
                },
                (FormEnding::LastStepOutput, WaitOutcome::Timeout) => ReceiptOutcome::Error {
                    message: "The workflow is still running. Try again in a moment.".to_owned(),
                    values: validation.values.clone(),
                },
                (FormEnding::Redirect(_), _) => {
                    ReceiptOutcome::Confirmation(config.ending_message.clone())
                }
            };
            let token = store_receipt(resolved.workflow_id, receipt);
            receipt_redirect(&path, &token)
        }
    }
}

async fn resolve_form(state: &AppState, path: &str) -> Result<Option<ResolvedTrigger>, Response> {
    match trigger::resolve(
        state,
        ironpipe_core::store::TriggerKind::Form,
        path,
        "trigger.form",
    )
    .await
    {
        Ok(resolved) => Ok(resolved),
        Err(error) => {
            tracing::error!(%error, "could not read a form trigger");
            Err(crate::pages::error_page(
                state,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Form unavailable",
                "Form unavailable",
                "The form could not be loaded. Try again later.",
            )
            .await)
        }
    }
}

fn normalize_path(raw: &str) -> String {
    raw.trim_matches('/').to_owned()
}

/// The published definition as the engine validates it.
///
/// The form trigger's validator predates the server's hidden field support, so a
/// hidden field is passed to the engine as plain text. The visitor still submits it
/// as hidden data and workflows see the same item.
fn runnable_definition(resolved: &ResolvedTrigger) -> ironpipe_core::Workflow {
    let mut definition = resolved.definition.clone();
    if let Some(node) = definition
        .nodes
        .iter_mut()
        .find(|node| node.id == resolved.node_id)
        && let Some(fields) = node.params.get_mut("fields").and_then(Value::as_array_mut)
    {
        for field in fields {
            if let Some(object) = field.as_object_mut()
                && object.get("type").and_then(Value::as_str) == Some("hidden")
            {
                object.insert("type".to_owned(), Value::String("text".to_owned()));
            }
        }
    }
    definition
}

fn form_action(path: &str) -> String {
    format!("/form/{path}")
}

fn form_page(branding: &Branding, heading: &str, body: &str, status: StatusCode) -> Response {
    let page = render_page(branding, heading, body, &[]);
    html_response(status, page, &csp_plain("'none'"), false)
}

fn field_values(
    config: &FormConfig,
    submitted: &HashMap<String, String>,
) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for field in &config.fields {
        let value = submitted.get(&field.key).cloned().unwrap_or_else(|| {
            if field.kind == form::FieldKind::Hidden {
                field.default_value.clone().unwrap_or_default()
            } else {
                String::new()
            }
        });
        values.insert(field.key.clone(), value);
    }
    values
}

fn receipt_redirect(path: &str, token: &str) -> Response {
    let location = format!("/form/{path}?done={token}");
    if let Some(response) = redirect_response(&location) {
        return response;
    }
    let mut response = StatusCode::SEE_OTHER.into_response();
    response
        .headers_mut()
        .insert(LOCATION, HeaderValue::from_static("/"));
    response
}

fn redirect_response(location: &str) -> Option<Response> {
    let value = HeaderValue::from_str(location).ok()?;
    let mut response = StatusCode::SEE_OTHER.into_response();
    let headers = response.headers_mut();
    headers.insert(LOCATION, value);
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Some(response)
}

fn store_receipt(workflow_id: WorkflowId, outcome: ReceiptOutcome) -> String {
    let token = crate::auth::random_token();
    let now = Instant::now();
    let mut map = receipts().lock().unwrap_or_else(PoisonError::into_inner);
    map.retain(|_, receipt| now.duration_since(receipt.created) < RECEIPT_TTL);
    if map.len() >= MAX_RECEIPTS
        && let Some(oldest) = map
            .iter()
            .min_by_key(|(_, receipt)| receipt.created)
            .map(|(token, _)| token.clone())
    {
        map.remove(&oldest);
    }
    map.insert(
        token.clone(),
        Receipt {
            workflow_id,
            outcome,
            created: now,
        },
    );
    token
}

fn receipt_for(token: &str, workflow_id: WorkflowId) -> Option<ReceiptOutcome> {
    let now = Instant::now();
    let map = receipts().lock().unwrap_or_else(PoisonError::into_inner);
    match map.get(token) {
        Some(receipt)
            if receipt.workflow_id == workflow_id
                && now.duration_since(receipt.created) < RECEIPT_TTL =>
        {
            Some(receipt.outcome.clone())
        }
        Some(_) => None,
        None => None,
    }
}

enum WaitOutcome {
    Success(ironpipe_core::RunResult),
    Waiting,
    Failed,
    Timeout,
}

async fn wait_for_run(
    mut receiver: broadcast::Receiver<ironpipe_core::RunEvent>,
    result: ResultFuture,
) -> WaitOutcome {
    let mut result_fut = result;
    let deadline = tokio::time::Instant::now() + WAIT_TIMEOUT;
    let mut receiver_open = true;
    loop {
        tokio::select! {
            res = &mut result_fut => {
                return match res {
                    Ok(result) if result.status == RunStatus::Success => WaitOutcome::Success(result),
                    Ok(_) => WaitOutcome::Failed,
                    Err(error) => {
                        tracing::error!(%error, "a form run failed before finishing");
                        WaitOutcome::Failed
                    }
                };
            }
            event = receiver.recv(), if receiver_open => {
                match event {
                    Ok(event) => {
                        if matches!(event.kind, RunEventKind::RunWaiting) {
                            return WaitOutcome::Waiting;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => receiver_open = false,
                }
            }
            () = tokio::time::sleep_until(deadline) => return WaitOutcome::Timeout,
        }
    }
}

fn format_output(items: &[Item]) -> String {
    if items.is_empty() {
        return "The workflow finished with no output.".to_owned();
    }
    let value = if items.len() == 1 {
        Value::Object(items[0].json.clone())
    } else {
        Value::Array(
            items
                .iter()
                .map(|item| Value::Object(item.json.clone()))
                .collect(),
        )
    };
    serde_json::to_string_pretty(&value)
        .unwrap_or_else(|_| "The workflow finished with no output.".to_owned())
}

async fn last_stored_output(state: &AppState, run_id: ironpipe_core::RunId) -> Option<String> {
    let stored = state.store().load_run(run_id).await.ok().flatten()?;
    let mut steps: Vec<_> = stored.steps;
    steps.sort_by_key(|step| step.seq);
    for step in steps.iter().rev() {
        if let Some(output) = &step.output {
            let items: Vec<Item> = output.values().flatten().cloned().collect();
            if !items.is_empty() {
                return Some(format_output(&items));
            }
        }
    }
    None
}
