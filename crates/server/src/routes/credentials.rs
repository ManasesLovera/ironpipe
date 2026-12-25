//! Routes of the `credentials` API area.
//!
//! Reads return metadata and which fields are set, never values. Updates without a
//! field keep its old value. Connection tests use short timeouts and only return
//! messages with the credential's values removed.

use std::{collections::BTreeMap, collections::BTreeSet, time::Duration};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use chrono::{DateTime, SubsecRound as _, Utc};
use ironpipe_ai::{AiClient, AiError};
use ironpipe_core::{
    Credential, CredentialId, Issue, NodeRegistry, ParamKind, Secret, Workflow, WorkflowId,
    store::{CredentialMeta, StoredCredential, WorkflowFilter},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::{
    credential_types::{CREDENTIAL_TYPES, CredentialType, find, lowercase_first},
    error::{ApiError, ApiJson},
    state::AppState,
};

/// Longest credential name accepted.
const MAX_NAME_CHARS: usize = 100;
/// How long a connection test or model list waits.
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);
/// Telegram's public Bot API address.
const TELEGRAM_API_BASE: &str = "https://api.telegram.org";
/// Most bytes read from a Telegram response.
const MAX_TELEGRAM_BODY: usize = 16 * 1024;
/// Longest diagnostic text a connection test or model list returns.
const MAX_MESSAGE_CHARS: usize = 300;

/// A credential without its values.
#[derive(Debug, Serialize)]
struct CredentialView {
    id: CredentialId,
    name: String,
    #[serde(rename = "type")]
    credential_type: String,
    fields_set: Vec<String>,
    used_by: Vec<UsedBy>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// A workflow that references a credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct UsedBy {
    id: WorkflowId,
    name: String,
}

/// A credential write: create, rename, or replace.
#[derive(Debug, Default, Deserialize)]
struct CredentialInput {
    #[serde(default)]
    name: String,
    #[serde(rename = "type", default)]
    credential_type: String,
    #[serde(default)]
    data: BTreeMap<String, String>,
}

/// Query of a credential deletion.
#[derive(Debug, Default, Deserialize)]
struct DeleteQuery {
    #[serde(default)]
    confirm: Option<String>,
}

/// The outcome of a credential connection test.
#[derive(Debug, Serialize)]
struct CredentialTest {
    ok: bool,
    message: String,
}

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/credential-types", get(credential_types))
        .route("/api/credentials", get(list).post(create))
        .route(
            "/api/credentials/{id}",
            get(read).put(update).delete(delete),
        )
        .route("/api/credentials/{id}/test", post(test_credential))
        .route("/api/credentials/{id}/models", get(models))
}

async fn credential_types() -> Json<&'static [CredentialType]> {
    Json(CREDENTIAL_TYPES)
}

async fn list(State(state): State<AppState>) -> Result<Json<Vec<CredentialView>>, ApiError> {
    let usage = workflow_usage(&state).await?;
    let mut views = Vec::new();
    for meta in state.store().list_credentials().await? {
        let stored = state
            .store()
            .get_credential(meta.id)
            .await?
            .ok_or_else(|| ApiError::not_found("credential"))?;
        let fields = state.secrets().decrypt_fields(meta.id, &stored.blob)?;
        let used_by = usage.get(&meta.id.to_string()).cloned().unwrap_or_default();
        views.push(view(&stored, secret_fields_set(&fields), used_by));
    }
    Ok(Json(views))
}

async fn read(
    State(state): State<AppState>,
    Path(id_text): Path<String>,
) -> Result<Json<CredentialView>, ApiError> {
    let (stored, fields) = load_credential(&state, &id_text).await?;
    let usage = workflow_usage(&state).await?;
    let used_by = usage
        .get(&stored.meta.id.to_string())
        .cloned()
        .unwrap_or_default();
    Ok(Json(view(&stored, secret_fields_set(&fields), used_by)))
}

async fn create(
    State(state): State<AppState>,
    ApiJson(input): ApiJson<CredentialInput>,
) -> Result<(StatusCode, Json<CredentialView>), ApiError> {
    let mut issues = Vec::new();
    let name = validate_name(&input.name, &mut issues);
    let prepared = collect_create_fields(&input, &mut issues);
    if !issues.is_empty() {
        return Err(validation_error(issues));
    }
    let (Some(name), Some((ty, fields))) = (name, prepared) else {
        return Err(ApiError::internal("credential validation missed an issue"));
    };
    let id = CredentialId::new();
    let now = state.clock().now().trunc_subsecs(3);
    let blob = state.secrets().encrypt_fields(id, &fields)?;
    let stored = StoredCredential {
        meta: CredentialMeta {
            id,
            name,
            credential_type: ty.credential_type.to_owned(),
            created_at: now,
            updated_at: now,
        },
        blob,
    };
    state.store().create_credential(stored.clone()).await?;
    Ok((
        StatusCode::CREATED,
        Json(view(&stored, fields.keys().cloned().collect(), Vec::new())),
    ))
}

async fn update(
    State(state): State<AppState>,
    Path(id_text): Path<String>,
    ApiJson(input): ApiJson<CredentialInput>,
) -> Result<Json<CredentialView>, ApiError> {
    let (stored, existing) = load_credential(&state, &id_text).await?;
    let id = stored.meta.id;
    let mut issues = Vec::new();
    let name = validate_name(&input.name, &mut issues);

    let requested_type = input.credential_type.trim();
    let type_name = if requested_type.is_empty() {
        stored.meta.credential_type.clone()
    } else if requested_type == stored.meta.credential_type {
        requested_type.to_owned()
    } else {
        issues.push(issue(
            "type",
            "A credential's type cannot be changed. Create a new credential instead.",
        ));
        stored.meta.credential_type.clone()
    };
    let Some(ty) = find(&type_name) else {
        issues.push(issue("type", "Choose a credential type."));
        return Err(validation_error(issues));
    };

    let fields = merge_update_fields(ty, &existing, &input.data, &mut issues);
    if !issues.is_empty() {
        return Err(validation_error(issues));
    }
    let Some(name) = name else {
        return Err(ApiError::internal(
            "credential name validation missed an issue",
        ));
    };

    let now = state.clock().now().trunc_subsecs(3);
    let blob = state.secrets().encrypt_fields(id, &fields)?;
    let updated = StoredCredential {
        meta: CredentialMeta {
            id,
            name,
            credential_type: ty.credential_type.to_owned(),
            created_at: stored.meta.created_at,
            updated_at: now,
        },
        blob,
    };
    state.store().update_credential(updated.clone()).await?;
    let usage = workflow_usage(&state).await?;
    let used_by = usage.get(&id.to_string()).cloned().unwrap_or_default();
    Ok(Json(view(
        &updated,
        fields.keys().cloned().collect(),
        used_by,
    )))
}

async fn delete(
    State(state): State<AppState>,
    Path(id_text): Path<String>,
    Query(query): Query<DeleteQuery>,
) -> Result<StatusCode, ApiError> {
    let id: CredentialId = id_text
        .parse()
        .map_err(|_| ApiError::not_found("credential"))?;
    state
        .store()
        .get_credential(id)
        .await?
        .ok_or_else(|| ApiError::not_found("credential"))?;

    let usage = workflow_usage(&state).await?;
    let used_by = usage.get(&id.to_string()).cloned().unwrap_or_default();
    let confirmed = query.confirm.as_deref() == Some("true");
    if !used_by.is_empty() && !confirmed {
        return Err(ApiError::conflict(
            "credential_in_use",
            format!(
                "This credential is used by {}. Confirm the deletion to delete it anyway.",
                workflow_names(&used_by)
            ),
        ));
    }
    state.store().delete_credential(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn test_credential(
    State(state): State<AppState>,
    Path(id_text): Path<String>,
) -> Result<Json<CredentialTest>, ApiError> {
    let (stored, fields) = load_credential(&state, &id_text).await?;
    let credential = core_credential(&stored, &fields);
    match stored.meta.credential_type.as_str() {
        "ai" => Ok(Json(test_ai(&state, &credential, &fields).await)),
        "telegram" => {
            let token = fields.get("token").map(Secret::expose).unwrap_or_default();
            Ok(Json(
                test_telegram(token, TELEGRAM_API_BASE, state.http(), &fields).await,
            ))
        }
        _ => Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not_testable",
            "This credential type does not have a connection test.",
        )),
    }
}

async fn models(
    State(state): State<AppState>,
    Path(id_text): Path<String>,
) -> Result<Json<Vec<String>>, ApiError> {
    let (stored, fields) = load_credential(&state, &id_text).await?;
    if stored.meta.credential_type != "ai" {
        return Err(ApiError::field(
            "type",
            "Model lists are only available for AI credentials.",
        ));
    }
    let credential = core_credential(&stored, &fields);
    let client =
        AiClient::from_credential(&credential, state.http().clone()).map_err(
            |error| match error {
                AiError::Config(message) => {
                    ApiError::field("data.base_url", safe_message(&message, &fields))
                }
                other => models_error(&other.to_string(), &fields),
            },
        )?;
    let models = client
        .with_timeout(CONNECTION_TIMEOUT)
        .list_models()
        .await
        .map_err(|error| match error {
            AiError::Config(message) => {
                ApiError::field("data.base_url", safe_message(&message, &fields))
            }
            other => models_error(&other.to_string(), &fields),
        })?;
    Ok(Json(models))
}

fn models_error(message: &str, fields: &BTreeMap<String, Secret>) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "models_unavailable",
        safe_message(message, fields),
    )
}

async fn test_ai(
    state: &AppState,
    credential: &Credential,
    fields: &BTreeMap<String, Secret>,
) -> CredentialTest {
    let result = match AiClient::from_credential(credential, state.http().clone()) {
        Ok(client) => client.with_timeout(CONNECTION_TIMEOUT).list_models().await,
        Err(error) => Err(error),
    };
    match result {
        Ok(_) => CredentialTest {
            ok: true,
            message: "Connected.".to_owned(),
        },
        Err(error) => CredentialTest {
            ok: false,
            message: safe_message(&error.to_string(), fields),
        },
    }
}

/// Tests a Telegram bot token against a Bot API base URL.
async fn test_telegram(
    token: &str,
    base_url: &str,
    http: &reqwest::Client,
    fields: &BTreeMap<String, Secret>,
) -> CredentialTest {
    if token.is_empty() {
        return CredentialTest {
            ok: false,
            message: "Enter the bot token.".to_owned(),
        };
    }
    if token.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return CredentialTest {
            ok: false,
            message: "The bot token contains characters that cannot be sent.".to_owned(),
        };
    }
    match tokio::time::timeout(CONNECTION_TIMEOUT, telegram_get_me(token, base_url, http)).await {
        Ok(Ok(username)) => CredentialTest {
            ok: true,
            message: match username {
                Some(username) => format!("Connected to @{username}."),
                None => "Connected.".to_owned(),
            },
        },
        Ok(Err(message)) => CredentialTest {
            ok: false,
            message: safe_message(&message, fields),
        },
        Err(_) => CredentialTest {
            ok: false,
            message: "Telegram took too long to respond. Try again.".to_owned(),
        },
    }
}

async fn telegram_get_me(
    token: &str,
    base_url: &str,
    http: &reqwest::Client,
) -> Result<Option<String>, String> {
    let mut url = Url::parse(base_url).map_err(|_| "Telegram's address is not valid.")?;
    url.path_segments_mut()
        .map_err(|_| "Telegram's address is not valid.")?
        .pop_if_empty()
        .push(&format!("bot{token}"))
        .push("getMe");
    let response = http.get(url).send().await.map_err(transport_message)?;
    let status = response.status();
    let body = read_limited(response).await?;
    let parsed = serde_json::from_slice::<Value>(&body).ok();
    if !status.is_success() {
        let description = parsed
            .as_ref()
            .and_then(|value| value.get("description"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let code = status.as_u16();
        return Err(match (code, description) {
            (401 | 404, _) => {
                "Telegram rejected the bot token. Check the bot token in the credential.".to_owned()
            }
            (code, Some(description)) => {
                format!("Telegram returned HTTP {code}: {description}")
            }
            (code, None) => {
                format!("Telegram returned HTTP {code}. Check the bot token in the credential.")
            }
        });
    }
    let value = parsed.ok_or_else(|| "Telegram sent an unexpected response.".to_owned())?;
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        let description = value
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty());
        return Err(match description {
            Some(description) => format!("Telegram reported an error: {description}"),
            None => "Telegram reported an error.".to_owned(),
        });
    }
    let username = value
        .pointer("/result/username")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    Ok(username)
}

async fn read_limited(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while body.len() < MAX_TELEGRAM_BODY {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = MAX_TELEGRAM_BODY - body.len();
                body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            }
            Ok(None) => break,
            Err(error) => return Err(transport_message(error)),
        }
    }
    Ok(body)
}

fn transport_message(error: reqwest::Error) -> String {
    let detail = error.without_url().to_string();
    if detail.trim().is_empty() {
        "Could not reach Telegram.".to_owned()
    } else {
        format!("Could not reach Telegram: {}", detail.trim())
    }
}

/// Removes every credential field value from `message` and bounds its length.
fn safe_message(message: &str, fields: &BTreeMap<String, Secret>) -> String {
    let mut values: Vec<&str> = fields
        .values()
        .map(Secret::expose)
        .filter(|value| !value.is_empty())
        .collect();
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    let mut redacted = message.to_owned();
    for value in values {
        redacted = redacted.replace(value, "[redacted]");
    }
    truncate_chars(redacted.trim(), MAX_MESSAGE_CHARS)
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

async fn load_credential(
    state: &AppState,
    id_text: &str,
) -> Result<(StoredCredential, BTreeMap<String, Secret>), ApiError> {
    let id: CredentialId = id_text
        .parse()
        .map_err(|_| ApiError::not_found("credential"))?;
    let stored = state
        .store()
        .get_credential(id)
        .await?
        .ok_or_else(|| ApiError::not_found("credential"))?;
    let fields = state.secrets().decrypt_fields(id, &stored.blob)?;
    Ok((stored, fields))
}

fn core_credential(stored: &StoredCredential, fields: &BTreeMap<String, Secret>) -> Credential {
    Credential {
        id: stored.meta.id,
        name: stored.meta.name.clone(),
        credential_type: stored.meta.credential_type.clone(),
        fields: fields.clone(),
    }
}

fn secret_fields_set(fields: &BTreeMap<String, Secret>) -> Vec<String> {
    fields
        .iter()
        .filter(|(_, value)| !value.expose().is_empty())
        .map(|(key, _)| key.clone())
        .collect()
}

fn view(
    stored: &StoredCredential,
    fields_set: Vec<String>,
    used_by: Vec<UsedBy>,
) -> CredentialView {
    CredentialView {
        id: stored.meta.id,
        name: stored.meta.name.clone(),
        credential_type: stored.meta.credential_type.clone(),
        fields_set,
        used_by,
        created_at: stored.meta.created_at,
        updated_at: stored.meta.updated_at,
    }
}

fn validate_name(name: &str, issues: &mut Vec<Issue>) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        issues.push(issue("name", "Enter a name for the credential."));
        return None;
    }
    if trimmed.chars().count() > MAX_NAME_CHARS {
        issues.push(issue("name", "Use at most 100 characters."));
        return None;
    }
    Some(trimmed.to_owned())
}

fn collect_create_fields(
    input: &CredentialInput,
    issues: &mut Vec<Issue>,
) -> Option<(&'static CredentialType, BTreeMap<String, String>)> {
    let Some(ty) = find(&input.credential_type) else {
        issues.push(issue("type", "Choose a credential type."));
        return None;
    };
    let mut fields = BTreeMap::new();
    for (key, value) in &input.data {
        if ty.field(key).is_none() {
            issues.push(issue(
                &format!("data.{key}"),
                format!("{} has no such field.", ty.name),
            ));
            continue;
        }
        if !value.is_empty() {
            fields.insert(key.clone(), value.clone());
        }
    }
    check_required(ty, &fields, issues);
    Some((ty, fields))
}

fn merge_update_fields(
    ty: &'static CredentialType,
    existing: &BTreeMap<String, Secret>,
    data: &BTreeMap<String, String>,
    issues: &mut Vec<Issue>,
) -> BTreeMap<String, String> {
    let mut fields: BTreeMap<String, String> = existing
        .iter()
        .filter(|(key, _)| ty.field(key).is_some())
        .map(|(key, value)| (key.clone(), value.expose().to_owned()))
        .collect();
    for (key, value) in data {
        if ty.field(key).is_none() {
            issues.push(issue(
                &format!("data.{key}"),
                format!("{} has no such field.", ty.name),
            ));
            continue;
        }
        if value.is_empty() {
            fields.remove(key);
        } else {
            fields.insert(key.clone(), value.clone());
        }
    }
    fields.retain(|_, value| !value.is_empty());
    check_required(ty, &fields, issues);
    fields
}

fn check_required(ty: &CredentialType, fields: &BTreeMap<String, String>, issues: &mut Vec<Issue>) {
    for field in ty.fields {
        if field.required && fields.get(field.key).is_none_or(String::is_empty) {
            issues.push(issue(
                &format!("data.{}", field.key),
                format!("Enter the {}.", lowercase_first(field.label)),
            ));
        }
    }
}

fn validation_error(issues: Vec<Issue>) -> ApiError {
    ApiError::validation("Fix the highlighted fields and try again.", issues)
}

fn issue(path: &str, message: impl Into<String>) -> Issue {
    Issue {
        path: path.to_owned(),
        node_id: None,
        message: message.into(),
    }
}

/// Finds every credential ID that workflows or their published versions reference.
async fn workflow_usage(state: &AppState) -> Result<BTreeMap<String, Vec<UsedBy>>, ApiError> {
    let store = state.store();
    let registry = state.registry();
    let mut summaries = Vec::new();
    for archived in [false, true] {
        let filter = WorkflowFilter {
            archived,
            limit: u32::MAX,
            ..WorkflowFilter::default()
        };
        summaries.extend(store.list_workflows(&filter).await?.workflows);
    }
    let mut usage: BTreeMap<String, Vec<UsedBy>> = BTreeMap::new();
    for summary in summaries {
        let Some(record) = store.get_workflow(summary.id).await? else {
            continue;
        };
        let mut references = BTreeSet::new();
        collect_workflow_references(registry, &record.draft, &mut references);
        for version in store.list_versions(summary.id).await? {
            collect_workflow_references(registry, &version.definition, &mut references);
        }
        for reference in references {
            usage.entry(reference).or_default().push(UsedBy {
                id: summary.id,
                name: summary.name.clone(),
            });
        }
    }
    Ok(usage)
}

fn collect_workflow_references(
    registry: &NodeRegistry,
    workflow: &Workflow,
    out: &mut BTreeSet<String>,
) {
    for node in &workflow.nodes {
        let Some(step) = registry.get(&node.node_type, node.type_version) else {
            continue;
        };
        let Value::Object(params) = &node.params else {
            continue;
        };
        for field in &step.descriptor().params {
            if let Some(value) = params.get(field.key) {
                collect_param_references(&field.kind, value, out);
            }
        }
    }
}

fn collect_param_references(kind: &ParamKind, value: &Value, out: &mut BTreeSet<String>) {
    match kind {
        ParamKind::Credential(_) => {
            if let Some(id) = value.as_str()
                && !id.is_empty()
            {
                out.insert(id.to_owned());
            }
        }
        ParamKind::List(fields) => {
            let Some(items) = value.as_array() else {
                return;
            };
            for item in items {
                let Some(object) = item.as_object() else {
                    continue;
                };
                for field in fields {
                    if let Some(value) = object.get(field.key) {
                        collect_param_references(&field.kind, value, out);
                    }
                }
            }
        }
        _ => {}
    }
}

fn workflow_names(used_by: &[UsedBy]) -> String {
    let names: Vec<&str> = used_by.iter().map(|used| used.name.as_str()).collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    use super::*;

    fn telegram_fields(token: &str) -> BTreeMap<String, Secret> {
        BTreeMap::from([("token".to_owned(), Secret::new(token))])
    }

    #[tokio::test]
    async fn telegram_test_passes_against_a_mock_server() {
        let server = MockServer::start().await;
        let token = "s3cret-token";
        Mock::given(method("GET"))
            .and(path(format!("/bot{token}/getMe")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok": true,
                "result": { "id": 1, "is_bot": true, "username": "demo_bot" }
            })))
            .mount(&server)
            .await;

        let fields = telegram_fields(token);
        let result = test_telegram(token, &server.uri(), &reqwest::Client::new(), &fields).await;
        assert!(result.ok, "{}", result.message);
        assert_eq!(result.message, "Connected to @demo_bot.");
        assert!(!result.message.contains(token));
    }

    #[tokio::test]
    async fn telegram_test_fails_with_a_safe_message_against_a_mock_server() {
        let server = MockServer::start().await;
        let token = "s3cret-token";
        Mock::given(method("GET"))
            .and(path(format!("/bot{token}/getMe")))
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "ok": false,
                "error_code": 401,
                "description": format!("Unauthorized for {token}")
            })))
            .mount(&server)
            .await;

        let fields = telegram_fields(token);
        let result = test_telegram(token, &server.uri(), &reqwest::Client::new(), &fields).await;
        assert!(!result.ok);
        assert!(
            result.message.contains("rejected the bot token"),
            "{}",
            result.message
        );
        assert!(!result.message.contains(token), "{}", result.message);

        // A server error is reported with its status.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503).set_body_string("down"))
            .mount(&server)
            .await;
        let result = test_telegram(token, &server.uri(), &reqwest::Client::new(), &fields).await;
        assert!(!result.ok);
        assert!(result.message.contains("503"), "{}", result.message);
        assert!(!result.message.contains(token), "{}", result.message);
    }

    #[tokio::test]
    async fn telegram_test_rejects_unusable_tokens_without_a_request() {
        let token = "bad token";
        let fields = telegram_fields(token);
        let result = test_telegram(
            token,
            "http://127.0.0.1:1",
            &reqwest::Client::new(),
            &fields,
        )
        .await;
        assert!(!result.ok);
        assert!(
            result.message.contains("cannot be sent"),
            "{}",
            result.message
        );
        assert!(!result.message.contains(token));
    }

    #[test]
    fn safe_message_hides_every_field_value() {
        let fields = BTreeMap::from([
            ("base_url".to_owned(), Secret::new("http://example.test/v1")),
            ("api_key".to_owned(), Secret::new("sk-live-123456")),
        ]);
        let message = safe_message(
            "The provider rejected sk-live-123456 at http://example.test/v1.",
            &fields,
        );
        assert!(!message.contains("sk-live-123456"), "{message}");
        assert!(!message.contains("example.test"), "{message}");
        assert!(message.contains("[redacted]"), "{message}");
    }
}
