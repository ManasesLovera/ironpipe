//! The `logic.wait` step.
//!
//! Waits for a duration, until a point in time, for a webhook call, or for a form
//! submission. The time-based modes emit the input items on `main` when the time
//! comes. A webhook or form wait emits the input items on `main` with the submitted
//! data, and emits them unchanged on `timeout` when its optional timeout passes first.
//!
//! Before suspending, the step creates its resume link, adds it to the step log so
//! the owner sees it in the run detail, and delivers it as configured: in the
//! webhook response, or with an HTTP POST to a notification address, optionally
//! authenticated with a credential.

use std::{collections::HashSet, time::Duration};

use base64::Engine as _;
use chrono::{DateTime, TimeDelta, Utc};
use ironpipe_core::{
    Item, JsonMap, LogLevel, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup,
    NodeOutcome, NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, ResponseBody,
    SelectOption, SuspendKind, SuspendRequest, TriggerResponse, async_trait,
};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value, json};

/// The `timeout` output port.
pub(crate) const TIMEOUT_PORT: &str = "timeout";

const MODE_DURATION: &str = "duration";
const MODE_UNTIL: &str = "until";
const MODE_WEBHOOK: &str = "webhook";
const MODE_FORM: &str = "form";

/// Delivery choices for the resume link.
pub(crate) const NOTIFY_DETAIL: &str = "detail";
pub(crate) const NOTIFY_WEBHOOK: &str = "webhook";
pub(crate) const NOTIFY_HTTP: &str = "http";

const AUTH_NONE: &str = "none";
const AUTH_BASIC: &str = "basic";
const AUTH_BEARER: &str = "bearer";
const AUTH_HEADER: &str = "header";

const DEFAULT_DURATION_MS: u64 = 60_000;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

const FORM_FIELD_TYPES: &[&str] = &[
    "text",
    "long_text",
    "email",
    "number",
    "date",
    "select",
    "checkbox",
    "hidden",
];

struct WaitNode {
    descriptor: NodeDescriptor,
}

impl WaitNode {
    fn new() -> Self {
        let mode = ParamField::new(
            "mode",
            "Wait for",
            ParamKind::Select(vec![
                SelectOption {
                    value: MODE_DURATION,
                    label: "A duration",
                },
                SelectOption {
                    value: MODE_UNTIL,
                    label: "Until a time",
                },
                SelectOption {
                    value: MODE_WEBHOOK,
                    label: "A webhook call",
                },
                SelectOption {
                    value: MODE_FORM,
                    label: "A form submission",
                },
            ]),
        )
        .required()
        .default_value(MODE_DURATION);

        let duration_ms = ParamField::new("duration_ms", "Duration", ParamKind::Duration)
            .required()
            .default_value(DEFAULT_DURATION_MS)
            .expressions()
            .once()
            .show_when("mode", vec![json!(MODE_DURATION)])
            .help("How long to wait, in milliseconds.");

        let until = ParamField::new("until", "Until", ParamKind::Text)
            .required()
            .expressions()
            .once()
            .show_when("mode", vec![json!(MODE_UNTIL)])
            .help(
                "A date and time with its offset, such as 2026-01-01T09:00:00Z \
                 or 2026-01-01T09:00:00-04:00.",
            );

        let title = ParamField::new("title", "Page title", ParamKind::Text)
            .default_value("")
            .expressions()
            .once()
            .show_when("mode", vec![json!(MODE_WEBHOOK), json!(MODE_FORM)])
            .help("Shown at the top of the page opened from the resume link.");

        let description = ParamField::new("description", "Description", ParamKind::LongText)
            .default_value("")
            .expressions()
            .once()
            .show_when("mode", vec![json!(MODE_WEBHOOK), json!(MODE_FORM)]);

        let fields = ParamField::new("fields", "Form fields", ParamKind::FormFields)
            .required()
            .default_value(json!([]))
            .show_when("mode", vec![json!(MODE_FORM)]);

        let submit_label = ParamField::new("submit_label", "Submit button label", ParamKind::Text)
            .default_value("Submit")
            .expressions()
            .once()
            .show_when("mode", vec![json!(MODE_FORM)]);

        let timeout_ms = ParamField::new("timeout_ms", "Timeout", ParamKind::Duration)
            .default_value(0)
            .expressions()
            .once()
            .show_when("mode", vec![json!(MODE_WEBHOOK), json!(MODE_FORM)])
            .help("Optional. After this many milliseconds, emit on the timeout output. 0 waits without a timeout.");

        let mut params = vec![
            mode,
            duration_ms,
            until,
            title,
            description,
            fields,
            submit_label,
            timeout_ms,
        ];
        params.extend(delivery_fields());

        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.wait",
                version: 1,
                name: "Wait",
                description: "Pauses until a time, a webhook call, or a form submission.",
                group: NodeGroup::Logic,
                icon: "clock",
                inputs: vec![MAIN_PORT],
                params,
                safe_to_repeat: true,
            },
        }
    }
}

/// Settings fields shared by the steps that deliver a resume link.
pub(crate) fn delivery_fields() -> Vec<ParamField> {
    vec![
        ParamField::new("notify", "Send the resume link", ParamKind::Select(vec![
            SelectOption {
                value: NOTIFY_DETAIL,
                label: "Show in run detail only",
            },
            SelectOption {
                value: NOTIFY_WEBHOOK,
                label: "Webhook response",
            },
            SelectOption {
                value: NOTIFY_HTTP,
                label: "HTTP call",
            },
        ]))
        .required()
        .default_value(NOTIFY_DETAIL)
        .help("The link is always shown in the run detail. Webhook response sends it in the reply to a waiting webhook trigger; HTTP call posts it as JSON to the notification address."),
        ParamField::new("notify_url", "Notification address", ParamKind::Text)
            .expressions()
            .once()
            .show_when("notify", vec![json!(NOTIFY_HTTP)])
            .help("Receives a POST with JSON that includes resume_url."),
        ParamField::new("notify_auth", "Authentication", ParamKind::Select(vec![
            SelectOption { value: AUTH_NONE, label: "None" },
            SelectOption { value: AUTH_BASIC, label: "Basic" },
            SelectOption { value: AUTH_BEARER, label: "Bearer" },
            SelectOption { value: AUTH_HEADER, label: "Header" },
        ]))
        .required()
        .default_value(AUTH_NONE)
        .show_when("notify", vec![json!(NOTIFY_HTTP)]),
        ParamField::new(
            "notify_basic",
            "Basic credential",
            ParamKind::Credential("basic"),
        )
        .show_when("notify_auth", vec![json!(AUTH_BASIC)]),
        ParamField::new(
            "notify_bearer",
            "Bearer credential",
            ParamKind::Credential("bearer"),
        )
        .show_when("notify_auth", vec![json!(AUTH_BEARER)]),
        ParamField::new(
            "notify_header",
            "Header credential",
            ParamKind::Credential("header"),
        )
        .show_when("notify_auth", vec![json!(AUTH_HEADER)]),
    ]
}

fn invalid_params(message: impl Into<String>) -> NodeError {
    NodeError::new("invalid_params", message)
}

fn cancelled_error() -> NodeError {
    NodeError::new("cancelled", "The step was cancelled.")
}

fn is_expression(value: &Value) -> bool {
    value.as_str().is_some_and(|text| text.contains("{{"))
}

fn string_param(params: &Value, key: &str) -> String {
    params
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Validates the resume-link delivery settings. Adds issues with paths relative to
/// the step parameters.
pub(crate) fn validate_delivery(params: &Map<String, Value>, issues: &mut Vec<ParamIssue>) {
    let notify = match params.get("notify") {
        None | Some(Value::Null) => NOTIFY_DETAIL,
        Some(Value::String(value))
            if [NOTIFY_DETAIL, NOTIFY_WEBHOOK, NOTIFY_HTTP].contains(&value.as_str()) =>
        {
            value.as_str()
        }
        Some(Value::String(_)) | Some(_) => {
            issues.push(ParamIssue::new(
                "notify",
                "Choose run detail, webhook response, or HTTP call.",
            ));
            return;
        }
    };
    if notify != NOTIFY_HTTP {
        return;
    }
    match params.get("notify_url") {
        Some(value) if is_expression(value) => {}
        None | Some(Value::Null) => issues.push(ParamIssue::new(
            "notify_url",
            "Enter the notification address.",
        )),
        Some(Value::String(url)) => {
            let trimmed = url.trim();
            if trimmed.is_empty() {
                issues.push(ParamIssue::new(
                    "notify_url",
                    "Enter the notification address.",
                ));
            } else {
                match url::Url::parse(trimmed) {
                    Ok(parsed)
                        if matches!(parsed.scheme(), "http" | "https")
                            && parsed.host().is_some() =>
                    {
                        if !parsed.username().is_empty() || parsed.password().is_some() {
                            issues.push(ParamIssue::new(
                                "notify_url",
                                "Remove the username and password from the URL and choose a credential.",
                            ));
                        }
                    }
                    _ => issues.push(ParamIssue::new(
                        "notify_url",
                        "Enter a URL that starts with http:// or https://.",
                    )),
                }
            }
        }
        Some(_) => {
            issues.push(ParamIssue::new(
                "notify_url",
                "The notification address must be text.",
            ));
        }
    }
    let auth = match params.get("notify_auth") {
        None | Some(Value::Null) => AUTH_NONE,
        Some(Value::String(value))
            if [AUTH_NONE, AUTH_BASIC, AUTH_BEARER, AUTH_HEADER].contains(&value.as_str()) =>
        {
            value.as_str()
        }
        Some(Value::String(_)) | Some(_) => {
            issues.push(ParamIssue::new(
                "notify_auth",
                "Choose none, basic, bearer, or header for authentication.",
            ));
            return;
        }
    };
    let (key, label) = match auth {
        AUTH_BASIC => ("notify_basic", "Basic"),
        AUTH_BEARER => ("notify_bearer", "Bearer"),
        AUTH_HEADER => ("notify_header", "header"),
        _ => return,
    };
    match params.get(key) {
        Some(Value::String(id)) if !id.trim().is_empty() => {}
        _ => issues.push(ParamIssue::new(
            key,
            format!("Choose a {label} credential."),
        )),
    }
}

fn validate_form_fields(fields: &Value, issues: &mut Vec<ParamIssue>) {
    let Some(entries) = fields.as_array() else {
        issues.push(ParamIssue::new("fields", "Fields must be a list."));
        return;
    };
    let mut seen = HashSet::new();
    for (i, field) in entries.iter().enumerate() {
        let path = format!("fields[{i}]");
        let Some(object) = field.as_object() else {
            issues.push(ParamIssue::new(path, "Each form field must be an object."));
            continue;
        };
        match object.get("key").and_then(Value::as_str).map(str::trim) {
            Some(key) if !key.is_empty() => {
                if !seen.insert(key.to_owned()) {
                    issues.push(ParamIssue::new(
                        format!("{path}.key"),
                        format!("The field key {key:?} is used twice."),
                    ));
                }
            }
            _ => issues.push(ParamIssue::new(
                format!("{path}.key"),
                "Enter a key for this form field.",
            )),
        }
        match object.get("type").and_then(Value::as_str) {
            Some(kind) if FORM_FIELD_TYPES.contains(&kind) => {}
            Some(other) => issues.push(ParamIssue::new(
                format!("{path}.type"),
                format!(
                    "Unknown field type {other:?}. Choose one of: {}.",
                    FORM_FIELD_TYPES.join(", ")
                ),
            )),
            None => issues.push(ParamIssue::new(
                format!("{path}.type"),
                "Choose a field type.",
            )),
        }
    }
}

fn validate_positive_number(
    object: &Map<String, Value>,
    key: &str,
    allow_zero: bool,
    message: &str,
    issues: &mut Vec<ParamIssue>,
) {
    let Some(value) = object.get(key) else {
        return;
    };
    if is_expression(value) {
        return;
    }
    let valid = value.as_u64().is_some_and(|ms| allow_zero || ms > 0);
    if !valid {
        issues.push(ParamIssue::new(key, message));
    }
}

/// Reads the current time from the injected clock through the documented `$now`
/// expression global.
pub(crate) async fn now_utc(ctx: &dyn NodeContext) -> Result<DateTime<Utc>, NodeError> {
    let value = ctx.run_script("return $now;", None).await?;
    let Some(text) = value.as_str() else {
        return Err(NodeError::new(
            "clock_unavailable",
            "The current time could not be read.",
        ));
    };
    DateTime::parse_from_rfc3339(text)
        .map(|time| time.with_timezone(&Utc))
        .map_err(|_| NodeError::new("clock_unavailable", "The current time could not be read."))
}

fn parse_duration_ms(params: &Value, key: &str, default: u64) -> Result<u64, NodeError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(number)) => number.as_u64().ok_or_else(|| {
            invalid_params(format!("{key} must be a whole number of milliseconds."))
        }),
        Some(_) => Err(invalid_params(format!(
            "{key} must be a whole number of milliseconds."
        ))),
    }
}

fn parse_wake_after(now: DateTime<Utc>, ms: u64) -> Result<DateTime<Utc>, NodeError> {
    let ms = i64::try_from(ms).map_err(|_| invalid_params("The duration is too long to wait."))?;
    let delta = TimeDelta::try_milliseconds(ms)
        .ok_or_else(|| invalid_params("The duration is too long to wait."))?;
    now.checked_add_signed(delta)
        .ok_or_else(|| invalid_params("The duration is too long to wait."))
}

fn parse_until(raw: &str) -> Result<DateTime<Utc>, NodeError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(NodeError::new(
            "invalid_until",
            "Enter a date and time with an offset, such as 2026-01-01T09:00:00Z.",
        ));
    }
    DateTime::parse_from_rfc3339(trimmed)
        .map(|time| time.with_timezone(&Utc))
        .map_err(|_| {
            NodeError::new(
                "invalid_until",
                "Use an ISO 8601 date and time with its offset, such as \
                 2026-01-01T09:00:00Z or 2026-01-01T09:00:00-04:00.",
            )
        })
}

fn timeout_ms(params: &Value) -> Result<Option<u64>, NodeError> {
    let ms = parse_duration_ms(params, "timeout_ms", 0)?;
    Ok((ms > 0).then_some(ms))
}

/// The optional timeout of a wait or approval step, as an absolute wake time.
pub(crate) async fn optional_timeout_wake(
    ctx: &dyn NodeContext,
    params: &Value,
) -> Result<Option<DateTime<Utc>>, NodeError> {
    let Some(ms) = timeout_ms(params)? else {
        return Ok(None);
    };
    Ok(Some(parse_wake_after(now_utc(ctx).await?, ms)?))
}

fn main_output(items: Vec<Item>) -> NodeOutcome {
    NodeOutcome::Output(PortMap::from([(MAIN_PORT.to_owned(), items)]))
}

fn timeout_output(items: Vec<Item>) -> NodeOutcome {
    NodeOutcome::Output(PortMap::from([(TIMEOUT_PORT.to_owned(), items)]))
}

fn submitted_items(items: Vec<Item>, value: Value) -> Vec<Item> {
    match value {
        Value::Object(map) => {
            if items.is_empty() {
                return vec![Item::new(map)];
            }
            items
                .into_iter()
                .map(|mut item| {
                    for (key, value) in &map {
                        item.json.insert(key.clone(), value.clone());
                    }
                    item
                })
                .collect()
        }
        other => {
            if items.is_empty() {
                let mut map = JsonMap::new();
                map.insert("submitted".to_owned(), other);
                return vec![Item::new(map)];
            }
            items
                .into_iter()
                .map(|mut item| {
                    item.json.insert("submitted".to_owned(), other.clone());
                    item
                })
                .collect()
        }
    }
}

fn delivery_payload(
    ctx: &dyn NodeContext,
    url: &str,
    kind: &str,
    expires_at: Option<DateTime<Utc>>,
) -> Value {
    json!({
        "resume_url": url,
        "run_id": ctx.run().run_id.to_string(),
        "step_id": ctx.node().id,
        "kind": kind,
        "expires_at": expires_at.map(|time| time.to_rfc3339()),
    })
}

async fn notification_credential(
    ctx: &dyn NodeContext,
    params: &Map<String, Value>,
    key: &str,
    expected: &str,
    label: &str,
) -> Result<ironpipe_core::Credential, NodeError> {
    let id = match params.get(key) {
        Some(Value::String(id)) if !id.trim().is_empty() => id.trim().to_owned(),
        _ => {
            return Err(NodeError::new(
                "invalid_credential",
                format!("Choose a {label} credential for the notification call."),
            ));
        }
    };
    let credential = ctx.credential(&id).await?;
    if credential.credential_type != expected {
        return Err(NodeError::new(
            "invalid_credential",
            format!("Choose a {label} credential for the notification call."),
        ));
    }
    Ok(credential)
}

async fn notification_headers(
    ctx: &dyn NodeContext,
    params: &Map<String, Value>,
) -> Result<HeaderMap, NodeError> {
    let auth = params
        .get("notify_auth")
        .and_then(Value::as_str)
        .unwrap_or(AUTH_NONE);
    let mut headers = HeaderMap::new();
    match auth {
        AUTH_NONE => {}
        AUTH_BASIC => {
            let credential =
                notification_credential(ctx, params, "notify_basic", "basic", "Basic").await?;
            let username = credential.field("username").ok_or_else(|| {
                NodeError::new(
                    "invalid_credential",
                    "The Basic credential is missing its username.",
                )
            })?;
            let password = credential.field("password").ok_or_else(|| {
                NodeError::new(
                    "invalid_credential",
                    "The Basic credential is missing its password.",
                )
            })?;
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
            let value = HeaderValue::from_str(&format!("Basic {encoded}")).map_err(|_| {
                NodeError::new(
                    "invalid_credential",
                    "The Basic credential contains characters that cannot be sent.",
                )
            })?;
            headers.insert(AUTHORIZATION, value);
        }
        AUTH_BEARER => {
            let credential =
                notification_credential(ctx, params, "notify_bearer", "bearer", "Bearer").await?;
            let token = credential.field("token").ok_or_else(|| {
                NodeError::new(
                    "invalid_credential",
                    "The Bearer credential is missing its token.",
                )
            })?;
            let value = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
                NodeError::new(
                    "invalid_credential",
                    "The Bearer credential contains characters that cannot be sent.",
                )
            })?;
            headers.insert(AUTHORIZATION, value);
        }
        AUTH_HEADER => {
            let credential =
                notification_credential(ctx, params, "notify_header", "header", "header").await?;
            let name = credential.field("name").ok_or_else(|| {
                NodeError::new(
                    "invalid_credential",
                    "The header credential is missing its name.",
                )
            })?;
            let value = credential.field("value").ok_or_else(|| {
                NodeError::new(
                    "invalid_credential",
                    "The header credential is missing its value.",
                )
            })?;
            let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
                NodeError::new(
                    "invalid_credential",
                    "The header credential has a header name that is not valid.",
                )
            })?;
            let header_value = HeaderValue::from_str(value).map_err(|_| {
                NodeError::new(
                    "invalid_credential",
                    "The header credential has a value that cannot be sent.",
                )
            })?;
            headers.insert(header_name, header_value);
        }
        _ => {
            return Err(NodeError::new(
                "invalid_params",
                "Choose none, basic, bearer, or header for authentication.",
            ));
        }
    }
    Ok(headers)
}

async fn send_http_notification(
    ctx: &dyn NodeContext,
    params: &Value,
    url: &str,
    kind: &str,
    expires_at: Option<DateTime<Utc>>,
) -> Result<(), NodeError> {
    let raw_url = params
        .get("notify_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| invalid_params("Enter the notification address."))?;
    let parsed = url::Url::parse(raw_url).map_err(|_| {
        invalid_params("Enter a notification address that starts with http:// or https://.")
    })?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(invalid_params(
            "Enter a notification address that starts with http:// or https:// and has no username or password.",
        ));
    }
    let object = params
        .as_object()
        .ok_or_else(|| invalid_params("The step parameters must be an object."))?;
    let headers = notification_headers(ctx, object).await?;
    let payload = delivery_payload(ctx, url, kind, expires_at);
    let request = ctx
        .http()
        .post(raw_url)
        .headers(headers)
        .timeout(HTTP_TIMEOUT)
        .json(&payload);
    let response = tokio::select! {
        biased;
        () = ctx.cancelled().cancelled() => return Err(cancelled_error()),
        result = request.send() => result,
    };
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            let detail = error.without_url().to_string();
            let detail = detail.trim();
            let message = if detail.is_empty() {
                "The resume link could not be delivered to the notification address.".to_owned()
            } else {
                format!("The resume link could not be delivered: {detail}.")
            };
            return Err(NodeError::new("notify_failed", message).retryable());
        }
    };
    if !response.status().is_success() {
        return Err(NodeError::new(
            "notify_failed",
            format!(
                "The notification address returned HTTP {}. Try again or check the notification address.",
                response.status().as_u16()
            ),
        )
        .retryable());
    }
    Ok(())
}

/// Adds the resume link to the step log and delivers it as configured.
pub(crate) async fn deliver_resume_link(
    ctx: &dyn NodeContext,
    params: &Value,
    url: &str,
    kind: &str,
    expires_at: Option<DateTime<Utc>>,
) -> Result<(), NodeError> {
    ctx.log(LogLevel::Info, &format!("Resume link: {url}"));
    let notify = params
        .get("notify")
        .and_then(Value::as_str)
        .unwrap_or(NOTIFY_DETAIL);
    match notify {
        NOTIFY_DETAIL => Ok(()),
        NOTIFY_WEBHOOK => {
            let payload = delivery_payload(ctx, url, kind, expires_at);
            let response = TriggerResponse {
                status: 200,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body: ResponseBody::Json(payload),
            };
            ctx.respond(response).await
        }
        NOTIFY_HTTP => send_http_notification(ctx, params, url, kind, expires_at).await,
        other => Err(invalid_params(format!(
            "Unknown resume link delivery choice {other:?}."
        ))),
    }
}

#[async_trait]
impl Node for WaitNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let Some(object) = params.as_object() else {
            return issues;
        };
        let mode = match object.get("mode") {
            None | Some(Value::Null) => MODE_DURATION,
            Some(Value::String(mode))
                if [MODE_DURATION, MODE_UNTIL, MODE_WEBHOOK, MODE_FORM]
                    .contains(&mode.as_str()) =>
            {
                mode.as_str()
            }
            Some(Value::String(_)) | Some(_) => {
                issues.push(ParamIssue::new(
                    "mode",
                    "Choose a duration, a time, a webhook call, or a form submission.",
                ));
                return issues;
            }
        };
        match mode {
            MODE_DURATION => validate_positive_number(
                object,
                "duration_ms",
                false,
                "Enter a duration of at least 1 millisecond.",
                &mut issues,
            ),
            MODE_UNTIL => match object.get("until") {
                None | Some(Value::Null) => {
                    issues.push(ParamIssue::new("until", "Enter a date and time."));
                }
                Some(value) if is_expression(value) => {}
                Some(Value::String(raw)) => {
                    if parse_until(raw).is_err() {
                        issues.push(ParamIssue::new(
                            "until",
                            "Use an ISO 8601 date and time with its offset, such as 2026-01-01T09:00:00Z.",
                        ));
                    }
                }
                Some(_) => issues.push(ParamIssue::new("until", "The wait time must be text.")),
            },
            MODE_FORM => {
                if let Some(fields) = object.get("fields") {
                    validate_form_fields(fields, &mut issues);
                }
            }
            _ => {}
        }
        if matches!(mode, MODE_WEBHOOK | MODE_FORM) {
            validate_positive_number(
                object,
                "timeout_ms",
                true,
                "The timeout must be a whole number of milliseconds.",
                &mut issues,
            );
            validate_delivery(object, &mut issues);
        }
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![MAIN_PORT.to_owned(), TIMEOUT_PORT.to_owned()]
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let params = ctx.params(0).await?;
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or(MODE_DURATION);
        match mode {
            MODE_DURATION => {
                let ms = parse_duration_ms(&params, "duration_ms", DEFAULT_DURATION_MS)?;
                if ms == 0 {
                    return Err(invalid_params(
                        "The duration must be at least 1 millisecond.",
                    ));
                }
                let wake_at = parse_wake_after(now_utc(ctx).await?, ms)?;
                Ok(NodeOutcome::Suspend(SuspendRequest {
                    kind: SuspendKind::Timer,
                    wake_at: Some(wake_at),
                    page: json!({ "kind": "timer", "mode": MODE_DURATION }),
                }))
            }
            MODE_UNTIL => {
                let raw = params
                    .get("until")
                    .and_then(Value::as_str)
                    .ok_or_else(|| NodeError::new("invalid_until", "Enter a date and time."))?;
                let wake_at = parse_until(raw)?;
                let now = now_utc(ctx).await?;
                if wake_at <= now {
                    ctx.log(
                        LogLevel::Info,
                        "The wait time has already passed, so the step continues.",
                    );
                    let mut input = input;
                    let items = input.remove(MAIN_PORT).unwrap_or_default();
                    return Ok(main_output(items));
                }
                Ok(NodeOutcome::Suspend(SuspendRequest {
                    kind: SuspendKind::Timer,
                    wake_at: Some(wake_at),
                    page: json!({ "kind": "timer", "mode": MODE_UNTIL }),
                }))
            }
            MODE_WEBHOOK | MODE_FORM => {
                let wake_at = optional_timeout_wake(ctx, &params).await?;
                let url = ctx.resume_url().await?;
                let kind = if mode == MODE_FORM {
                    SuspendKind::Form
                } else {
                    SuspendKind::Webhook
                };
                deliver_resume_link(ctx, &params, &url, mode, wake_at).await?;
                let title = string_param(&params, "title");
                let description = string_param(&params, "description");
                let page = if mode == MODE_FORM {
                    let fields = params.get("fields").cloned().unwrap_or_else(|| json!([]));
                    if !fields.is_array() {
                        return Err(invalid_params("Fields must be a list."));
                    }
                    let submit_label = {
                        let label = string_param(&params, "submit_label");
                        let trimmed = label.trim();
                        if trimmed.is_empty() {
                            "Submit".to_owned()
                        } else {
                            trimmed.to_owned()
                        }
                    };
                    json!({
                        "kind": "wait",
                        "mode": MODE_FORM,
                        "title": title,
                        "description": description,
                        "fields": fields,
                        "submit_label": submit_label,
                    })
                } else {
                    json!({
                        "kind": "wait",
                        "mode": MODE_WEBHOOK,
                        "title": title,
                        "description": description,
                    })
                };
                Ok(NodeOutcome::Suspend(SuspendRequest {
                    kind,
                    wake_at,
                    page,
                }))
            }
            other => Err(invalid_params(format!(
                "Unknown wait mode {other:?}. Use duration, until, webhook, or form."
            ))),
        }
    }

    async fn resume(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
        data: ironpipe_core::ResumeData,
    ) -> Result<NodeOutcome, NodeError> {
        if ctx.cancelled().is_cancelled() {
            return Err(cancelled_error());
        }
        let mut input = input;
        let items = input.remove(MAIN_PORT).unwrap_or_default();
        match data {
            ironpipe_core::ResumeData::Timer => Ok(main_output(items)),
            ironpipe_core::ResumeData::TimedOut => Ok(timeout_output(items)),
            ironpipe_core::ResumeData::Submitted(value) => {
                Ok(main_output(submitted_items(items, value)))
            }
            ironpipe_core::ResumeData::ChildFinished(_) => Err(NodeError::new(
                "unexpected_resume",
                "The Wait step can only continue when its wait ends.",
            )),
        }
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(WaitNode::new());
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use ironpipe_core::{
        NodeSpec, ResumeData, SuspendKind,
        testkit::{FakeClock, FakeContext},
    };

    use super::*;

    fn item(value: Value) -> Item {
        Item::new(value.as_object().unwrap().clone())
    }

    fn main_input(items: Vec<Item>) -> PortMap {
        PortMap::from([(MAIN_PORT.to_owned(), items)])
    }

    fn context(node: &WaitNode, params: Value, clock: DateTime<Utc>) -> FakeContext {
        let fake = std::sync::Arc::new(FakeClock::new(clock));
        FakeContext::builder(NodeSpec::new("w", "logic.wait").with_params(params))
            .descriptor(node.descriptor())
            .items(vec![item(json!({ "order": 1 }))])
            .clock(fake)
            .build()
    }

    #[test]
    fn descriptor_has_the_expected_ports_and_params() {
        let node = WaitNode::new();
        let descriptor = node.descriptor();
        assert_eq!(descriptor.node_type, "logic.wait");
        assert_eq!(descriptor.group, NodeGroup::Logic);
        assert!(descriptor.safe_to_repeat);
        assert_eq!(node.outputs(&json!({})), vec!["main", "timeout"]);
        let keys: Vec<&str> = descriptor.params.iter().map(|field| field.key).collect();
        for expected in [
            "mode",
            "duration_ms",
            "until",
            "fields",
            "timeout_ms",
            "notify",
            "notify_url",
            "notify_auth",
        ] {
            assert!(keys.contains(&expected), "missing param {expected}");
        }
    }

    #[test]
    fn validate_reports_bad_modes_and_settings() {
        let node = WaitNode::new();
        assert!(
            node.validate(&json!({ "mode": "later" }))
                .iter()
                .any(|issue| issue.path == "mode")
        );
        assert!(
            node.validate(&json!({ "mode": "duration", "duration_ms": 0 }))
                .iter()
                .any(|issue| issue.path == "duration_ms")
        );
        assert!(
            node.validate(&json!({ "mode": "until", "until": "tomorrow" }))
                .iter()
                .any(|issue| issue.path == "until")
        );
        assert!(
            node.validate(&json!({
                "mode": "form",
                "fields": [
                    { "key": "name", "type": "text" },
                    { "key": "name", "type": "text" }
                ]
            }))
            .iter()
            .any(|issue| issue.path == "fields[1].key")
        );
        assert!(
            node.validate(&json!({
                "mode": "webhook",
                "notify": "http",
                "notify_url": "ftp://example.com",
                "notify_auth": "bearer"
            }))
            .iter()
            .any(|issue| issue.path == "notify_url")
        );
        assert!(
            node.validate(&json!({
                "mode": "webhook",
                "notify": "http",
                "notify_url": "https://example.com/hook",
                "notify_auth": "bearer"
            }))
            .iter()
            .any(|issue| issue.path == "notify_bearer")
        );
        assert!(
            node.validate(&json!({ "mode": "duration", "duration_ms": "{{ $json.ms }}" }))
                .is_empty()
        );
    }

    #[tokio::test]
    async fn waits_for_a_duration_and_resumes_with_the_input() {
        let node = WaitNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let ctx = context(
            &node,
            json!({ "mode": "duration", "duration_ms": 5000 }),
            start,
        );
        let NodeOutcome::Suspend(request) = node.execute(&ctx, main_input(vec![])).await.unwrap()
        else {
            panic!("expected suspend");
        };
        assert_eq!(request.kind, SuspendKind::Timer);
        assert_eq!(request.wake_at, Some(start + TimeDelta::milliseconds(5000)));
        let items = vec![item(json!({ "order": 1 }))];
        let NodeOutcome::Output(ports) = node
            .resume(&ctx, main_input(items.clone()), ResumeData::Timer)
            .await
            .unwrap()
        else {
            panic!("expected output");
        };
        assert_eq!(ports[MAIN_PORT], items);
        assert!(!ports.contains_key(TIMEOUT_PORT));
    }

    #[tokio::test]
    async fn waits_until_a_time_and_continues_at_once_when_it_passed() {
        let node = WaitNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let future = start + TimeDelta::seconds(30);
        let ctx = context(
            &node,
            json!({ "mode": "until", "until": future.to_rfc3339() }),
            start,
        );
        let NodeOutcome::Suspend(request) = node.execute(&ctx, main_input(vec![])).await.unwrap()
        else {
            panic!("expected suspend");
        };
        assert_eq!(request.kind, SuspendKind::Timer);
        assert_eq!(request.wake_at, Some(future));

        let past = start - TimeDelta::seconds(1);
        let ctx = context(
            &node,
            json!({ "mode": "until", "until": past.to_rfc3339() }),
            start,
        );
        let items = vec![item(json!({ "order": 1 }))];
        let NodeOutcome::Output(ports) =
            node.execute(&ctx, main_input(items.clone())).await.unwrap()
        else {
            panic!("expected immediate output");
        };
        assert_eq!(ports[MAIN_PORT], items);
    }

    #[tokio::test]
    async fn webhook_wait_suspends_logs_the_link_and_merges_submitted_data() {
        let node = WaitNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let ctx = context(
            &node,
            json!({
                "mode": "webhook",
                "title": "Waiting for the call",
                "timeout_ms": 3000
            }),
            start,
        );
        let NodeOutcome::Suspend(request) = node.execute(&ctx, main_input(vec![])).await.unwrap()
        else {
            panic!("expected suspend");
        };
        assert_eq!(request.kind, SuspendKind::Webhook);
        assert_eq!(request.wake_at, Some(start + TimeDelta::milliseconds(3000)));
        assert_eq!(request.page["mode"], "webhook");
        assert_eq!(request.page["title"], "Waiting for the call");
        assert!(
            ctx.logs()
                .iter()
                .any(|entry| entry.message.contains("/resume/test-w"))
        );

        let items = vec![item(json!({ "order": 1 }))];
        let NodeOutcome::Output(ports) = node
            .resume(
                &ctx,
                main_input(items),
                ResumeData::Submitted(json!({ "status": "paid", "order": 2 })),
            )
            .await
            .unwrap()
        else {
            panic!("expected output");
        };
        assert_eq!(
            Value::Object(ports[MAIN_PORT][0].json.clone()),
            json!({ "order": 2, "status": "paid" })
        );
    }

    #[tokio::test]
    async fn form_wait_carries_fields_and_times_out_on_the_timeout_port() {
        let node = WaitNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let ctx = context(
            &node,
            json!({
                "mode": "form",
                "title": "Tell us more",
                "description": "One detail",
                "submit_label": "Send it",
                "fields": [{
                    "key": "note",
                    "label": "Note",
                    "type": "text",
                    "required": true,
                    "placeholder": "",
                    "options": []
                }]
            }),
            start,
        );
        let NodeOutcome::Suspend(request) = node.execute(&ctx, main_input(vec![])).await.unwrap()
        else {
            panic!("expected suspend");
        };
        assert_eq!(request.kind, SuspendKind::Form);
        assert_eq!(request.wake_at, None);
        assert_eq!(request.page["title"], "Tell us more");
        assert_eq!(request.page["submit_label"], "Send it");
        assert_eq!(request.page["fields"][0]["key"], "note");

        let items = vec![item(json!({ "order": 1 }))];
        let NodeOutcome::Output(ports) = node
            .resume(&ctx, main_input(items.clone()), ResumeData::TimedOut)
            .await
            .unwrap()
        else {
            panic!("expected output");
        };
        assert_eq!(ports[TIMEOUT_PORT], items);
        assert!(!ports.contains_key(MAIN_PORT));
    }

    #[tokio::test]
    async fn webhook_notification_answers_the_trigger_with_the_resume_url() {
        let node = WaitNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let ctx = context(
            &node,
            json!({ "mode": "webhook", "notify": "webhook" }),
            start,
        );
        let outcome = node.execute(&ctx, main_input(vec![])).await.unwrap();
        assert!(matches!(outcome, NodeOutcome::Suspend(_)));
        let responses = ctx.responses();
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0].status, 200);
        let ResponseBody::Json(body) = &responses[0].body else {
            panic!("expected a JSON body");
        };
        assert!(
            body["resume_url"]
                .as_str()
                .is_some_and(|url| url.ends_with("/resume/test-w"))
        );
        assert_eq!(body["step_id"], "w");
    }

    #[tokio::test]
    async fn http_notification_posts_the_link_with_the_chosen_credential() {
        use ironpipe_core::{Credential, CredentialId, Secret};
        use std::collections::BTreeMap;
        use wiremock::matchers::{body_partial_json, header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let node = WaitNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/notify"))
            .and(header("authorization", "Bearer notify-token-value"))
            .and(body_partial_json(json!({
                "resume_url": "http://localhost:7878/resume/test-w",
                "step_id": "w",
                "kind": "webhook"
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let credential = Credential {
            id: CredentialId::new(),
            name: "Notifier".to_owned(),
            credential_type: "bearer".to_owned(),
            fields: BTreeMap::from([("token".to_owned(), Secret::new("notify-token-value"))]),
        };
        let fake = std::sync::Arc::new(FakeClock::new(start));
        let ctx = FakeContext::builder(NodeSpec::new("w", "logic.wait").with_params(json!({
            "mode": "webhook",
            "notify": "http",
            "notify_url": format!("{}/notify", server.uri()),
            "notify_auth": "bearer",
            "notify_bearer": credential.id.to_string(),
        })))
        .descriptor(node.descriptor())
        .items(vec![item(json!({ "order": 1 }))])
        .clock(fake)
        .credential(credential)
        .build();
        let outcome = node.execute(&ctx, main_input(vec![])).await.unwrap();
        assert!(matches!(outcome, NodeOutcome::Suspend(_)));
        server.verify().await;
    }

    #[tokio::test]
    async fn failed_http_notification_fails_the_step_with_a_retryable_error() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let node = WaitNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/notify"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let ctx = context(
            &node,
            json!({
                "mode": "webhook",
                "notify": "http",
                "notify_url": format!("{}/notify", server.uri())
            }),
            start,
        );
        let error = node.execute(&ctx, main_input(vec![])).await.unwrap_err();
        assert_eq!(error.code, "notify_failed");
        assert!(error.retryable);
        assert!(!error.message.contains("secret"));
    }

    #[tokio::test]
    async fn unexpected_resume_value_is_rejected() {
        let node = WaitNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let ctx = context(&node, json!({ "mode": "duration" }), start);
        let _ = node.execute(&ctx, main_input(vec![])).await.unwrap();
        // A fresh context with an uncancelled token is used by the fake; only check
        // that the unexpected resume value is rejected.
        let error = node
            .resume(
                &ctx,
                main_input(vec![]),
                ResumeData::ChildFinished(Value::Null),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "unexpected_resume");
    }
}
