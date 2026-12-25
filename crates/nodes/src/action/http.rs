//! The `action.http` step.

use std::{sync::Arc, time::Duration};

use base64::Engine as _;
use futures_util::{StreamExt, TryStreamExt, stream};
use ironpipe_core::{
    Item, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, SelectOption,
};
use reqwest::{
    Method, StatusCode, Url,
    header::{
        AUTHORIZATION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, HeaderMap,
        HeaderName, HeaderValue, LOCATION, RETRY_AFTER, TRANSFER_ENCODING,
    },
};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

mod client;
mod curl;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub use client::build_client;
pub use curl::{CurlImportError, import_curl};

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_CONCURRENCY: u64 = 4;
const MAX_CONCURRENCY: u64 = 16;
const DEFAULT_MAX_REDIRECTS: u64 = 5;
const MAX_REDIRECTS_LIMIT: u64 = 20;
const DEFAULT_MAX_RESPONSE_BYTES: u64 = 5 * 1024 * 1024;
/// The longest wait taken from `Retry-After`.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

const MODE_ALL: &str = "all";
const MODE_EACH: &str = "each";
const AUTH_NONE: &str = "none";
const AUTH_BASIC: &str = "basic";
const AUTH_BEARER: &str = "bearer";
const AUTH_HEADER: &str = "header";
const BODY_NONE: &str = "none";
const BODY_JSON: &str = "json";
const BODY_FORM: &str = "form";
const BODY_TEXT: &str = "text";
const RESPONSE_AUTO: &str = "auto";
const RESPONSE_JSON: &str = "json";
const RESPONSE_TEXT: &str = "text";
const REDIRECT_FOLLOW: &str = "follow";
const REDIRECT_NONE: &str = "none";

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

/// The `action.http` step.
struct HttpNode {
    descriptor: NodeDescriptor,
}

impl HttpNode {
    fn new() -> Self {
        let params = vec![
            ParamField::new(
                "method",
                "Method",
                ParamKind::Select(vec![
                    SelectOption { value: "GET", label: "GET" },
                    SelectOption { value: "POST", label: "POST" },
                    SelectOption { value: "PUT", label: "PUT" },
                    SelectOption { value: "PATCH", label: "PATCH" },
                    SelectOption { value: "DELETE", label: "DELETE" },
                    SelectOption { value: "HEAD", label: "HEAD" },
                    SelectOption { value: "OPTIONS", label: "OPTIONS" },
                ]),
            )
            .required()
            .default_value("GET")
            .expressions()
            .help("The HTTP method."),
            ParamField::new("url", "URL", ParamKind::Text)
                .required()
                .expressions()
                .help("The address to call, starting with http:// or https://."),
            ParamField::new("query", "Query parameters", ParamKind::KeyValue)
                .expressions()
                .help("Added to the URL. Names may repeat."),
            ParamField::new("headers", "Headers", ParamKind::KeyValue)
                .expressions()
                .help("Request headers. Names may repeat."),
            ParamField::new(
                "auth_type",
                "Authentication",
                ParamKind::Select(vec![
                    SelectOption { value: AUTH_NONE, label: "None" },
                    SelectOption { value: AUTH_BASIC, label: "Basic" },
                    SelectOption { value: AUTH_BEARER, label: "Bearer" },
                    SelectOption { value: AUTH_HEADER, label: "Header" },
                ]),
            )
            .required()
            .default_value(AUTH_NONE)
            .help("Credentials are not sent again when a redirect changes origin."),
            ParamField::new("auth_basic", "Basic credential", ParamKind::Credential("basic"))
                .required()
                .show_when("auth_type", vec![json!(AUTH_BASIC)]),
            ParamField::new(
                "auth_bearer",
                "Bearer credential",
                ParamKind::Credential("bearer"),
            )
            .required()
            .show_when("auth_type", vec![json!(AUTH_BEARER)]),
            ParamField::new(
                "auth_header",
                "Header credential",
                ParamKind::Credential("header"),
            )
            .required()
            .show_when("auth_type", vec![json!(AUTH_HEADER)]),
            ParamField::new(
                "body_type",
                "Body",
                ParamKind::Select(vec![
                    SelectOption { value: BODY_NONE, label: "None" },
                    SelectOption { value: BODY_JSON, label: "JSON" },
                    SelectOption { value: BODY_FORM, label: "Form" },
                    SelectOption { value: BODY_TEXT, label: "Text" },
                ]),
            )
            .required()
            .default_value(BODY_NONE),
            ParamField::new("body_json", "JSON body", ParamKind::Json)
                .expressions()
                .show_when("body_type", vec![json!(BODY_JSON)])
                .help("Any JSON value."),
            ParamField::new("body_form", "Form fields", ParamKind::KeyValue)
                .expressions()
                .show_when("body_type", vec![json!(BODY_FORM)])
                .help("Sent as application/x-www-form-urlencoded. Names may repeat."),
            ParamField::new("body_text", "Text body", ParamKind::LongText)
                .expressions()
                .show_when("body_type", vec![json!(BODY_TEXT)]),
            ParamField::new("content_type", "Content type", ParamKind::Text)
                .expressions()
                .default_value("text/plain")
                .show_when("body_type", vec![json!(BODY_TEXT)])
                .help("Used when no Content-Type header is set."),
            ParamField::new(
                "response_type",
                "Response",
                ParamKind::Select(vec![
                    SelectOption { value: RESPONSE_AUTO, label: "Automatic" },
                    SelectOption { value: RESPONSE_JSON, label: "JSON" },
                    SelectOption { value: RESPONSE_TEXT, label: "Text" },
                ]),
            )
            .required()
            .default_value(RESPONSE_AUTO)
            .help("Automatic reads JSON when the response type says JSON, and text otherwise."),
            ParamField::new("include_status", "Include status", ParamKind::Boolean)
                .default_value(false)
                .help("Adds the response status to each output item."),
            ParamField::new("include_headers", "Include headers", ParamKind::Boolean)
                .default_value(false)
                .help("Adds the response headers to each output item."),
            ParamField::new(
                "mode",
                "Mode",
                ParamKind::Select(vec![
                    SelectOption { value: MODE_ALL, label: "Once for all items" },
                    SelectOption { value: MODE_EACH, label: "Once for each item" },
                ]),
            )
            .required()
            .default_value(MODE_ALL)
            .help("Send one request, or one request for each input item."),
            ParamField::new("concurrency", "Concurrency", ParamKind::Number)
                .default_value(DEFAULT_CONCURRENCY)
                .show_when("mode", vec![json!(MODE_EACH)])
                .help("How many per-item requests run at once, from 1 to 16. Results keep item order."),
            ParamField::new("timeout_ms", "Timeout", ParamKind::Duration)
                .default_value(DEFAULT_TIMEOUT_MS)
                .help("The longest time to wait for each request, in milliseconds."),
            ParamField::new(
                "redirect",
                "Redirects",
                ParamKind::Select(vec![
                    SelectOption { value: REDIRECT_FOLLOW, label: "Follow" },
                    SelectOption { value: REDIRECT_NONE, label: "Do not follow" },
                ]),
            )
            .required()
            .default_value(REDIRECT_FOLLOW),
            ParamField::new("max_redirects", "Maximum redirects", ParamKind::Number)
                .default_value(DEFAULT_MAX_REDIRECTS)
                .show_when("redirect", vec![json!(REDIRECT_FOLLOW)])
                .help("How many redirects to follow before failing, from 0 to 20."),
            ParamField::new(
                "max_response_bytes",
                "Maximum response size",
                ParamKind::Number,
            )
            .default_value(DEFAULT_MAX_RESPONSE_BYTES)
            .help("The largest response body to accept, in bytes."),
        ];
        Self {
            descriptor: NodeDescriptor {
                node_type: "action.http",
                version: 1,
                name: "HTTP Request",
                description: "Call an HTTP API.",
                group: NodeGroup::Action,
                icon: "globe",
                inputs: vec![MAIN_PORT],
                params,
                safe_to_repeat: false,
            },
        }
    }
}

fn invalid_params(message: impl Into<String>) -> NodeError {
    NodeError::new("invalid_params", message)
}

fn cancelled_error() -> NodeError {
    NodeError::new("cancelled", "The step was cancelled.")
}

fn credential_error(message: impl Into<String>) -> NodeError {
    NodeError::new("invalid_credential", message)
}

fn main_output(items: Vec<Item>) -> NodeOutcome {
    NodeOutcome::Output(PortMap::from([(MAIN_PORT.to_owned(), items)]))
}

fn string_field(
    params: &Map<String, Value>,
    key: &str,
    label: &str,
    default: Option<&str>,
) -> Result<Option<String>, NodeError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default.map(str::to_owned)),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(invalid_params(format!("{label} must be text."))),
    }
}

fn number_field(
    params: &Map<String, Value>,
    key: &str,
    label: &str,
    default: u64,
) -> Result<u64, NodeError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(number)) => number
            .as_u64()
            .ok_or_else(|| invalid_params(format!("{label} must be a whole number."))),
        Some(_) => Err(invalid_params(format!("{label} must be a whole number."))),
    }
}

fn bool_field(
    params: &Map<String, Value>,
    key: &str,
    label: &str,
    default: bool,
) -> Result<bool, NodeError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(invalid_params(format!("{label} must be on or off."))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyType {
    None,
    Json,
    Form,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponseType {
    Auto,
    Json,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    All,
    Each,
}

/// Settings shared by every request of one execution.
#[derive(Debug, Clone)]
struct Settings {
    body_type: BodyType,
    response_type: ResponseType,
    include_status: bool,
    include_headers: bool,
    mode: Mode,
    concurrency: usize,
    timeout: Duration,
    follow_redirects: bool,
    max_redirects: usize,
    max_response_bytes: u64,
}

impl Settings {
    fn from_params(params: &Map<String, Value>) -> Result<Self, NodeError> {
        let body_type = match string_field(params, "body_type", "The body type", Some(BODY_NONE))?
            .unwrap_or_else(|| BODY_NONE.to_owned())
            .as_str()
        {
            BODY_NONE => BodyType::None,
            BODY_JSON => BodyType::Json,
            BODY_FORM => BodyType::Form,
            BODY_TEXT => BodyType::Text,
            _ => {
                return Err(invalid_params(
                    "Choose none, json, form, or text for the body.",
                ));
            }
        };
        let response_type = match string_field(
            params,
            "response_type",
            "The response type",
            Some(RESPONSE_AUTO),
        )?
        .unwrap_or_else(|| RESPONSE_AUTO.to_owned())
        .as_str()
        {
            RESPONSE_AUTO => ResponseType::Auto,
            RESPONSE_JSON => ResponseType::Json,
            RESPONSE_TEXT => ResponseType::Text,
            _ => {
                return Err(invalid_params(
                    "Choose auto, json, or text for the response.",
                ));
            }
        };
        let include_status = bool_field(params, "include_status", "Include status", false)?;
        let include_headers = bool_field(params, "include_headers", "Include headers", false)?;
        let mode = match string_field(params, "mode", "The mode", Some(MODE_ALL))?
            .unwrap_or_else(|| MODE_ALL.to_owned())
            .as_str()
        {
            MODE_ALL => Mode::All,
            MODE_EACH => Mode::Each,
            _ => {
                return Err(invalid_params(
                    "Choose \"all\" to send one request or \"each\" to send one per item.",
                ));
            }
        };
        let concurrency = number_field(params, "concurrency", "Concurrency", DEFAULT_CONCURRENCY)?;
        if concurrency == 0 || concurrency > MAX_CONCURRENCY {
            return Err(invalid_params(format!(
                "Concurrency must be between 1 and {MAX_CONCURRENCY}."
            )));
        }
        let timeout_ms = number_field(params, "timeout_ms", "The timeout", DEFAULT_TIMEOUT_MS)?;
        if timeout_ms == 0 {
            return Err(invalid_params(
                "The timeout must be at least 1 millisecond.",
            ));
        }
        let follow_redirects = match string_field(
            params,
            "redirect",
            "The redirect setting",
            Some(REDIRECT_FOLLOW),
        )?
        .unwrap_or_else(|| REDIRECT_FOLLOW.to_owned())
        .as_str()
        {
            REDIRECT_FOLLOW => true,
            REDIRECT_NONE => false,
            _ => return Err(invalid_params("Choose whether to follow redirects.")),
        };
        let max_redirects = number_field(
            params,
            "max_redirects",
            "Maximum redirects",
            DEFAULT_MAX_REDIRECTS,
        )?;
        if max_redirects > MAX_REDIRECTS_LIMIT {
            return Err(invalid_params(format!(
                "Maximum redirects must be between 0 and {MAX_REDIRECTS_LIMIT}."
            )));
        }
        let max_response_bytes = number_field(
            params,
            "max_response_bytes",
            "The maximum response size",
            DEFAULT_MAX_RESPONSE_BYTES,
        )?;
        if max_response_bytes == 0 {
            return Err(invalid_params(
                "The maximum response size must be at least 1 byte.",
            ));
        }
        Ok(Self {
            body_type,
            response_type,
            include_status,
            include_headers,
            mode,
            concurrency: usize::try_from(concurrency).unwrap_or(MAX_CONCURRENCY as usize),
            timeout: Duration::from_millis(timeout_ms),
            follow_redirects,
            max_redirects: usize::try_from(max_redirects).unwrap_or(MAX_REDIRECTS_LIMIT as usize),
            max_response_bytes,
        })
    }
}

/// Authentication headers for every request of one execution.
#[derive(Debug, Clone, Default)]
struct Auth {
    headers: HeaderMap,
    /// Header names that carry credentials and must be dropped on a cross-origin redirect.
    credential_headers: Vec<HeaderName>,
}

async fn load_auth(ctx: &dyn NodeContext, params: &Map<String, Value>) -> Result<Auth, NodeError> {
    let kind = string_field(
        params,
        "auth_type",
        "The authentication type",
        Some(AUTH_NONE),
    )?
    .unwrap_or_else(|| AUTH_NONE.to_owned());
    match kind.as_str() {
        AUTH_NONE => Ok(Auth::default()),
        AUTH_BASIC => {
            let credential = credential_for(ctx, params, "auth_basic", "basic", "Basic").await?;
            let username = credential
                .field("username")
                .ok_or_else(|| credential_error("The Basic credential is missing its username."))?;
            let password = credential
                .field("password")
                .ok_or_else(|| credential_error("The Basic credential is missing its password."))?;
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
            let value = HeaderValue::from_str(&format!("Basic {encoded}")).map_err(|_| {
                credential_error("The Basic credential contains characters that cannot be sent.")
            })?;
            let mut headers = HeaderMap::new();
            headers.insert(AUTHORIZATION, value);
            Ok(Auth {
                headers,
                credential_headers: vec![AUTHORIZATION],
            })
        }
        AUTH_BEARER => {
            let credential = credential_for(ctx, params, "auth_bearer", "bearer", "Bearer").await?;
            let token = credential
                .field("token")
                .ok_or_else(|| credential_error("The Bearer credential is missing its token."))?;
            let value = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
                credential_error("The Bearer credential contains characters that cannot be sent.")
            })?;
            let mut headers = HeaderMap::new();
            headers.insert(AUTHORIZATION, value);
            Ok(Auth {
                headers,
                credential_headers: vec![AUTHORIZATION],
            })
        }
        AUTH_HEADER => {
            let credential = credential_for(ctx, params, "auth_header", "header", "header").await?;
            let name = credential
                .field("name")
                .ok_or_else(|| credential_error("The header credential is missing its name."))?;
            let value = credential
                .field("value")
                .ok_or_else(|| credential_error("The header credential is missing its value."))?;
            let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
                credential_error("The header credential has a header name that is not valid.")
            })?;
            let header_value = HeaderValue::from_str(value).map_err(|_| {
                credential_error("The header credential has a value that cannot be sent.")
            })?;
            let mut headers = HeaderMap::new();
            headers.insert(header_name.clone(), header_value);
            Ok(Auth {
                headers,
                credential_headers: vec![header_name],
            })
        }
        _ => Err(invalid_params(
            "Choose none, basic, bearer, or header for authentication.",
        )),
    }
}

async fn credential_for(
    ctx: &dyn NodeContext,
    params: &Map<String, Value>,
    key: &str,
    expected_type: &str,
    label: &str,
) -> Result<ironpipe_core::Credential, NodeError> {
    let id = match params.get(key) {
        Some(Value::String(id)) if !id.trim().is_empty() => id.trim().to_owned(),
        _ => {
            return Err(invalid_params(format!(
                "Choose a {label} credential in the authentication section."
            )));
        }
    };
    let credential = ctx.credential(&id).await?;
    if credential.credential_type != expected_type {
        return Err(credential_error(format!(
            "Choose a {label} credential for this step."
        )));
    }
    Ok(credential)
}

fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null => Some(String::new()),
        Value::Array(_) | Value::Object(_) => None,
    }
}

/// Reads a `KeyValue` parameter. Errors never include values.
fn key_values(value: Option<&Value>, label: &str) -> Result<Vec<(String, String)>, NodeError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Value::Array(entries) = value else {
        return Err(invalid_params(format!("The {label} list is not valid.")));
    };
    let mut pairs = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let position = index + 1;
        let Value::Object(entry) = entry else {
            return Err(invalid_params(format!(
                "{label} {position} must have a name and a value."
            )));
        };
        let name = match entry.get("name") {
            Some(Value::String(name)) if !name.trim().is_empty() => name.clone(),
            _ => {
                return Err(invalid_params(format!(
                    "Enter a name for {label} {position}."
                )));
            }
        };
        let value = match entry.get("value") {
            None => String::new(),
            Some(value) => scalar_text(value).ok_or_else(|| {
                invalid_params(format!(
                    "The value of {label} {position} must be text or a number."
                ))
            })?,
        };
        pairs.push((name, value));
    }
    Ok(pairs)
}

fn parse_method(raw: &str) -> Result<Method, NodeError> {
    let method = raw.trim().to_ascii_uppercase();
    match method.as_str() {
        "GET" => Ok(Method::GET),
        "POST" => Ok(Method::POST),
        "PUT" => Ok(Method::PUT),
        "PATCH" => Ok(Method::PATCH),
        "DELETE" => Ok(Method::DELETE),
        "HEAD" => Ok(Method::HEAD),
        "OPTIONS" => Ok(Method::OPTIONS),
        _ => Err(invalid_params(
            "The method must be GET, POST, PUT, PATCH, DELETE, HEAD, or OPTIONS.",
        )),
    }
}

fn parse_url(raw: &str) -> Result<Url, NodeError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid_params("Enter a URL."));
    }
    let url = Url::parse(trimmed).map_err(|_| {
        invalid_params(
            "The URL is not valid. Enter an address that starts with http:// or https://.",
        )
    })?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(invalid_params(
            "The URL must start with http:// or https://.",
        ));
    }
    if url.host().is_none() {
        return Err(invalid_params("The URL needs a host name or address."));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid_params(
            "Remove the username and password from the URL and choose a credential in the \
             authentication section.",
        ));
    }
    Ok(url)
}

/// One request, before it is sent.
struct Prepared {
    method: Method,
    url: Url,
    headers: HeaderMap,
    body: Option<Vec<u8>>,
}

fn prepare(
    params: &Map<String, Value>,
    settings: &Settings,
    auth: &Auth,
) -> Result<Prepared, NodeError> {
    let method = parse_method(
        &string_field(params, "method", "The method", Some("GET"))?
            .unwrap_or_else(|| "GET".to_owned()),
    )?;
    let mut url = parse_url(
        &string_field(params, "url", "The URL", None)?
            .ok_or_else(|| invalid_params("Enter a URL."))?,
    )?;
    let query = key_values(params.get("query"), "query parameter")?;
    if !query.is_empty() {
        let mut pairs = url.query_pairs_mut();
        for (name, value) in &query {
            pairs.append_pair(name, value);
        }
    }

    let mut headers = HeaderMap::new();
    for (name, value) in key_values(params.get("headers"), "header")? {
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| invalid_params("A header name is not valid."))?;
        let header_value = HeaderValue::from_str(&value)
            .map_err(|_| invalid_params(format!("The value of the header {name} is not valid.")))?;
        headers.append(header_name, header_value);
    }
    for (name, value) in &auth.headers {
        headers.insert(name.clone(), value.clone());
    }

    let mut body = None;
    match settings.body_type {
        BodyType::None => {}
        BodyType::Json => {
            let value = params.get("body_json").cloned().unwrap_or(Value::Null);
            let bytes = serde_json::to_vec(&value).map_err(|error| {
                invalid_params(format!("The JSON body could not be encoded: {error}"))
            })?;
            body = Some(bytes);
            if !headers.contains_key(CONTENT_TYPE) {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            }
        }
        BodyType::Form => {
            let pairs = key_values(params.get("body_form"), "form field")?;
            let mut serializer = url::form_urlencoded::Serializer::new(String::new());
            for (name, value) in &pairs {
                serializer.append_pair(name, value);
            }
            let encoded = serializer.finish();
            body = Some(encoded.into_bytes());
            if !headers.contains_key(CONTENT_TYPE) {
                headers.insert(
                    CONTENT_TYPE,
                    HeaderValue::from_static("application/x-www-form-urlencoded"),
                );
            }
        }
        BodyType::Text => {
            let text = match params.get("body_text") {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(text)) => text.clone(),
                Some(_) => return Err(invalid_params("The text body must be text.")),
            };
            body = Some(text.into_bytes());
            if !headers.contains_key(CONTENT_TYPE) {
                let content_type = match params.get("content_type") {
                    None | Some(Value::Null) => "text/plain".to_owned(),
                    Some(Value::String(value)) if !value.trim().is_empty() => {
                        value.trim().to_owned()
                    }
                    Some(Value::String(_)) => {
                        return Err(invalid_params("The content type must not be empty."));
                    }
                    Some(_) => return Err(invalid_params("The content type must be text.")),
                };
                let value = HeaderValue::from_str(&content_type)
                    .map_err(|_| invalid_params("The content type is not valid."))?;
                headers.insert(CONTENT_TYPE, value);
            }
        }
    }

    Ok(Prepared {
        method,
        url,
        headers,
        body,
    })
}

/// The final response of a request, after redirects.
struct ResponseData {
    method: Method,
    url: Url,
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

fn display_url(url: &Url) -> String {
    let mut clean = url.clone();
    let _ = clean.set_username("");
    let _ = clean.set_password(None);
    clean.set_query(None);
    clean.set_fragment(None);
    clean.to_string()
}

fn is_redirect(status: StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

/// Resolves a redirect target and updates the method and headers for the next hop.
/// Returns whether the body must be dropped.
fn next_hop(
    current: &Url,
    location: &HeaderValue,
    status: StatusCode,
    method: &mut Method,
    headers: &mut HeaderMap,
    credential_headers: &[HeaderName],
) -> Result<(Url, bool), NodeError> {
    let raw = location.to_str().map_err(|_| {
        NodeError::new(
            "invalid_redirect",
            "The server sent a redirect address that is not valid text.",
        )
    })?;
    let next = current.join(raw).map_err(|_| {
        NodeError::new(
            "invalid_redirect",
            "The server sent a redirect to an address that is not valid.",
        )
    })?;
    if next.scheme() != "http" && next.scheme() != "https" {
        return Err(NodeError::new(
            "invalid_redirect",
            "The server sent a redirect to a different kind of address than http or https.",
        ));
    }
    if next.host().is_none() {
        return Err(NodeError::new(
            "invalid_redirect",
            "The server sent a redirect to an address without a host.",
        ));
    }
    if !next.username().is_empty() || next.password().is_some() {
        return Err(NodeError::new(
            "invalid_redirect",
            "The server sent a redirect with a username or password. Credentials are never \
             taken from redirects.",
        ));
    }

    let mut drop_body = false;
    match status.as_u16() {
        301 | 302 if *method == Method::POST => {
            *method = Method::GET;
            drop_body = true;
        }
        303 => {
            if *method != Method::HEAD {
                *method = Method::GET;
            }
            drop_body = true;
        }
        _ => {}
    }
    if drop_body {
        headers.remove(CONTENT_TYPE);
        headers.remove(CONTENT_LENGTH);
        headers.remove(CONTENT_ENCODING);
        headers.remove(TRANSFER_ENCODING);
    }

    if next.origin() != current.origin() {
        for name in credential_headers {
            headers.remove(name);
        }
        headers.remove(AUTHORIZATION);
        headers.remove(COOKIE);
        headers.remove("cookie2");
        headers.remove("proxy-authorization");
    }
    Ok((next, drop_body))
}

fn map_transport_error(error: reqwest::Error, method: &Method, url: &Url) -> NodeError {
    if client::is_blocked_error(&error) {
        return NodeError::new(
            "blocked_network",
            format!(
                "{method} {} was blocked because it points to a private or reserved network \
                 address. Ask the server owner to allow private networks or use a public address.",
                display_url(url)
            ),
        );
    }
    let target = display_url(url);
    let timed_out = error.is_timeout();
    let message = error.without_url();
    if timed_out {
        NodeError::new(
            "http_timeout",
            format!("{method} {target} timed out. Increase the timeout or check the service."),
        )
        .retryable()
    } else {
        NodeError::new(
            "http_connection",
            format!(
                "{method} {target} could not be reached: {message}. Check the URL and that the \
                 service is available."
            ),
        )
        .retryable()
    }
}

async fn send_hop(
    client: &reqwest::Client,
    cancel: &CancellationToken,
    method: &Method,
    url: &Url,
    headers: &HeaderMap,
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<reqwest::Response, NodeError> {
    let mut builder = client
        .request(method.clone(), url.clone())
        .timeout(timeout)
        .headers(headers.clone());
    if let Some(bytes) = body {
        builder = builder.body(bytes.to_vec());
    }
    let request = builder.build().map_err(|error| {
        invalid_params(format!(
            "The request could not be built: {}",
            error.without_url()
        ))
    })?;
    tokio::select! {
        _ = cancel.cancelled() => Err(cancelled_error()),
        result = client.execute(request) => result.map_err(|error| map_transport_error(error, method, url)),
    }
}

fn too_large(method: &Method, url: &Url, max_bytes: u64) -> NodeError {
    NodeError::new(
        "response_too_large",
        format!(
            "{method} {} returned more than {max_bytes} bytes. Increase the maximum response \
             size or request less data.",
            display_url(url)
        ),
    )
}

async fn read_body(
    response: &mut reqwest::Response,
    cancel: &CancellationToken,
    max_bytes: u64,
    method: &Method,
    url: &Url,
) -> Result<Vec<u8>, NodeError> {
    if let Some(length) = response.content_length()
        && length > max_bytes
    {
        return Err(too_large(method, url, max_bytes));
    }
    let mut body = Vec::new();
    loop {
        let chunk = tokio::select! {
            _ = cancel.cancelled() => return Err(cancelled_error()),
            chunk = response.chunk() => chunk.map_err(|error| map_transport_error(error, method, url))?,
        };
        let Some(chunk) = chunk else {
            break;
        };
        if body.len() as u64 + chunk.len() as u64 > max_bytes {
            return Err(too_large(method, url, max_bytes));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let raw = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.bytes().all(|byte| byte.is_ascii_digit()) {
        let seconds: u64 = raw.parse().ok()?;
        return Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER));
    }
    let date = chrono::DateTime::parse_from_rfc2822(raw).ok()?;
    let wait = date
        .with_timezone(&chrono::Utc)
        .signed_duration_since(chrono::Utc::now());
    let wait = wait.to_std().ok()?;
    Some(wait.min(MAX_RETRY_AFTER))
}

fn status_error(status: StatusCode, headers: &HeaderMap, method: &Method, url: &Url) -> NodeError {
    let code = status.as_u16();
    let retryable = matches!(code, 408 | 425 | 429 | 500..=599);
    let advice = if retryable {
        "Try again later or check the service."
    } else {
        "Check the request and the service."
    };
    let mut error = NodeError::new(
        "http_status",
        format!("{method} {} returned {status}. {advice}", display_url(url)),
    )
    .with_details(json!({ "status": code }));
    if retryable {
        error = error.retryable();
        if let Some(wait) = retry_after(headers) {
            error = error.with_retry_after(wait);
        }
    }
    error
}

fn parse_response_body(
    body: &[u8],
    response_type: ResponseType,
    content_type: Option<&str>,
    method: &Method,
    url: &Url,
) -> Result<Value, NodeError> {
    // HEAD responses and 204, 205, and 304 answers have no body even when the headers
    // still carry a JSON content type.
    if body.is_empty() {
        return Ok(match response_type {
            ResponseType::Json => Value::Null,
            ResponseType::Auto | ResponseType::Text => Value::String(String::new()),
        });
    }
    let parse_json = || {
        serde_json::from_slice::<Value>(body).map_err(|error| {
            NodeError::new(
                "invalid_response",
                format!(
                    "{method} {} did not return valid JSON: {error}. Check the response or set \
                     the response type to Text.",
                    display_url(url)
                ),
            )
        })
    };
    match response_type {
        ResponseType::Json => parse_json(),
        ResponseType::Text => Ok(Value::String(String::from_utf8_lossy(body).into_owned())),
        ResponseType::Auto => {
            let looks_json =
                content_type.is_some_and(|value| value.to_ascii_lowercase().contains("json"));
            if looks_json {
                parse_json()
            } else {
                Ok(Value::String(String::from_utf8_lossy(body).into_owned()))
            }
        }
    }
}

async fn send_request(
    client: &reqwest::Client,
    cancel: &CancellationToken,
    prepared: Prepared,
    credential_headers: &[HeaderName],
    settings: &Settings,
) -> Result<ResponseData, NodeError> {
    let Prepared {
        mut method,
        mut url,
        mut headers,
        mut body,
    } = prepared;
    let mut redirects = 0usize;
    loop {
        let mut response = send_hop(
            client,
            cancel,
            &method,
            &url,
            &headers,
            body.as_deref(),
            settings.timeout,
        )
        .await?;
        let status = response.status();
        if settings.follow_redirects
            && is_redirect(status)
            && let Some(location) = response.headers().get(LOCATION).cloned()
        {
            if redirects >= settings.max_redirects {
                let limit = settings.max_redirects;
                let advice = if limit == 0 {
                    "Redirects are turned off for this step. Turn them on or use the final address."
                } else {
                    "Increase the maximum redirects or use the final address."
                };
                return Err(NodeError::new(
                    "too_many_redirects",
                    format!(
                        "{method} {} redirected more than {limit} times. {advice}",
                        display_url(&url)
                    ),
                ));
            }
            let (next_url, drop_body) = next_hop(
                &url,
                &location,
                status,
                &mut method,
                &mut headers,
                credential_headers,
            )?;
            if drop_body {
                body = None;
            }
            url = next_url;
            redirects += 1;
            continue;
        }
        let response_headers = response.headers().clone();
        if status.as_u16() >= 400 {
            return Err(status_error(status, &response_headers, &method, &url));
        }
        let bytes = read_body(
            &mut response,
            cancel,
            settings.max_response_bytes,
            &method,
            &url,
        )
        .await?;
        return Ok(ResponseData {
            method,
            url,
            status,
            headers: response_headers,
            body: bytes,
        });
    }
}

fn headers_json(headers: &HeaderMap) -> Value {
    let mut map = Map::new();
    for (name, value) in headers {
        let text = String::from_utf8_lossy(value.as_bytes()).into_owned();
        match map.get_mut(name.as_str()) {
            Some(Value::String(existing)) => {
                existing.push_str(", ");
                existing.push_str(&text);
            }
            _ => {
                map.insert(name.as_str().to_owned(), Value::String(text));
            }
        }
    }
    Value::Object(map)
}

fn response_item(data: ResponseData, settings: &Settings) -> Result<Item, NodeError> {
    let content_type = data
        .headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    let body = parse_response_body(
        &data.body,
        settings.response_type,
        content_type,
        &data.method,
        &data.url,
    )?;
    let mut item = Map::new();
    item.insert("body".into(), body);
    if settings.include_status {
        item.insert("status".into(), json!(data.status.as_u16()));
    }
    if settings.include_headers {
        item.insert("headers".into(), headers_json(&data.headers));
    }
    Ok(Item::new(item))
}

#[ironpipe_core::async_trait]
impl Node for HttpNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let Some(object) = params.as_object() else {
            return issues;
        };
        if let Some(value) = object.get("method") {
            match value {
                Value::Null => {}
                Value::String(method) => {
                    let upper = method.trim().to_ascii_uppercase();
                    if !upper.contains("{{") && !METHODS.contains(&upper.as_str()) {
                        issues.push(ParamIssue::new(
                            "method",
                            "Choose GET, POST, PUT, PATCH, DELETE, HEAD, or OPTIONS.",
                        ));
                    }
                }
                _ => issues.push(ParamIssue::new(
                    "method",
                    "Choose GET, POST, PUT, PATCH, DELETE, HEAD, or OPTIONS.",
                )),
            }
        }
        match object.get("url") {
            None | Some(Value::Null) => issues.push(ParamIssue::new("url", "Enter a URL.")),
            Some(Value::String(url)) => {
                let trimmed = url.trim();
                if trimmed.is_empty() {
                    issues.push(ParamIssue::new("url", "Enter a URL."));
                } else if !trimmed.contains("{{") {
                    match Url::parse(trimmed) {
                        Ok(parsed)
                            if (parsed.scheme() == "http" || parsed.scheme() == "https")
                                && parsed.host().is_some() =>
                        {
                            if !parsed.username().is_empty() || parsed.password().is_some() {
                                issues.push(ParamIssue::new(
                                    "url",
                                    "Remove the username and password from the URL and choose a \
                                     credential in the authentication section.",
                                ));
                            }
                        }
                        _ => issues.push(ParamIssue::new(
                            "url",
                            "Enter a URL that starts with http:// or https://.",
                        )),
                    }
                }
            }
            Some(_) => issues.push(ParamIssue::new("url", "The URL must be text.")),
        }
        check_key_values(object, "query", "query parameter", &mut issues);
        check_key_values(object, "headers", "header", &mut issues);

        let auth_type = match object.get("auth_type") {
            None | Some(Value::Null) => Some(AUTH_NONE),
            Some(Value::String(value))
                if [AUTH_NONE, AUTH_BASIC, AUTH_BEARER, AUTH_HEADER].contains(&value.as_str()) =>
            {
                Some(value.as_str())
            }
            Some(Value::String(value)) if value.contains("{{") => None,
            Some(_) => {
                issues.push(ParamIssue::new(
                    "auth_type",
                    "Choose none, basic, bearer, or header for authentication.",
                ));
                None
            }
        };
        match auth_type {
            Some(AUTH_BASIC) => check_credential(object, "auth_basic", "Basic", &mut issues),
            Some(AUTH_BEARER) => check_credential(object, "auth_bearer", "Bearer", &mut issues),
            Some(AUTH_HEADER) => check_credential(object, "auth_header", "header", &mut issues),
            _ => {}
        }

        let body_type = match object.get("body_type") {
            None | Some(Value::Null) => Some(BODY_NONE),
            Some(Value::String(value))
                if [BODY_NONE, BODY_JSON, BODY_FORM, BODY_TEXT].contains(&value.as_str()) =>
            {
                Some(value.as_str())
            }
            Some(Value::String(_)) => {
                issues.push(ParamIssue::new(
                    "body_type",
                    "Choose none, json, form, or text for the body.",
                ));
                None
            }
            Some(_) => {
                issues.push(ParamIssue::new(
                    "body_type",
                    "Choose none, json, form, or text for the body.",
                ));
                None
            }
        };
        match body_type {
            Some(BODY_FORM) => check_key_values(object, "body_form", "form field", &mut issues),
            Some(BODY_TEXT) => {
                match object.get("body_text") {
                    None | Some(Value::Null) | Some(Value::String(_)) => {}
                    Some(_) => {
                        issues.push(ParamIssue::new("body_text", "The text body must be text."))
                    }
                }
                match object.get("content_type") {
                    None | Some(Value::Null) => {}
                    Some(Value::String(value)) if !value.trim().is_empty() => {}
                    Some(Value::String(_)) => issues.push(ParamIssue::new(
                        "content_type",
                        "The content type must not be empty.",
                    )),
                    Some(_) => issues.push(ParamIssue::new(
                        "content_type",
                        "The content type must be text.",
                    )),
                }
            }
            _ => {}
        }

        match object.get("response_type") {
            None | Some(Value::Null) => {}
            Some(Value::String(value))
                if [RESPONSE_AUTO, RESPONSE_JSON, RESPONSE_TEXT].contains(&value.as_str()) => {}
            Some(_) => issues.push(ParamIssue::new(
                "response_type",
                "Choose auto, json, or text for the response.",
            )),
        }
        match object.get("mode") {
            None | Some(Value::Null) => {}
            Some(Value::String(value)) if value == MODE_ALL || value == MODE_EACH => {}
            Some(_) => issues.push(ParamIssue::new(
                "mode",
                "Choose \"all\" to send one request or \"each\" to send one per item.",
            )),
        }
        check_integer_range(
            object,
            "concurrency",
            "concurrency",
            1,
            MAX_CONCURRENCY,
            &mut issues,
        );
        if let Some(value) = object.get("timeout_ms") {
            match value {
                Value::Null => {}
                Value::Number(number) if number.as_u64().is_some_and(|value| value > 0) => {}
                _ => issues.push(ParamIssue::new(
                    "timeout_ms",
                    "The timeout must be a positive number of milliseconds.",
                )),
            }
        }
        match object.get("redirect") {
            None | Some(Value::Null) => {}
            Some(Value::String(value)) if value == REDIRECT_FOLLOW || value == REDIRECT_NONE => {}
            Some(_) => issues.push(ParamIssue::new(
                "redirect",
                "Choose whether to follow redirects.",
            )),
        }
        check_integer_range(
            object,
            "max_redirects",
            "maximum redirects",
            0,
            MAX_REDIRECTS_LIMIT,
            &mut issues,
        );
        check_integer_range(
            object,
            "max_response_bytes",
            "maximum response size",
            1,
            u64::MAX,
            &mut issues,
        );
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![MAIN_PORT.to_owned()]
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let count: usize = input.values().map(Vec::len).sum();
        if count == 0 {
            return Ok(main_output(Vec::new()));
        }

        let first = ctx.params(0).await?;
        let Value::Object(first_params) = &first else {
            return Err(invalid_params("The step parameters must be an object."));
        };
        let settings = Settings::from_params(first_params)?;
        let auth = load_auth(ctx, first_params).await?;

        match settings.mode {
            Mode::All => {
                let prepared = prepare(first_params, &settings, &auth)?;
                let data = send_request(
                    ctx.http(),
                    ctx.cancelled(),
                    prepared,
                    &auth.credential_headers,
                    &settings,
                )
                .await?;
                Ok(main_output(vec![response_item(data, &settings)?]))
            }
            Mode::Each => {
                let first_params = Arc::new(first);
                let items = stream::iter(0..count)
                    .map(|index| {
                        let settings = settings.clone();
                        let auth = auth.clone();
                        let first = Arc::clone(&first_params);
                        async move {
                            let params = if index == 0 {
                                first.as_ref().clone()
                            } else {
                                ctx.params(index).await?
                            };
                            let Value::Object(params) = params else {
                                return Err(invalid_params(
                                    "The step parameters must be an object.",
                                ));
                            };
                            let prepared = prepare(&params, &settings, &auth)?;
                            let data = send_request(
                                ctx.http(),
                                ctx.cancelled(),
                                prepared,
                                &auth.credential_headers,
                                &settings,
                            )
                            .await?;
                            response_item(data, &settings)
                        }
                    })
                    .buffered(settings.concurrency)
                    .try_collect::<Vec<_>>()
                    .await?;
                Ok(main_output(items))
            }
        }
    }
}

fn check_key_values(
    object: &Map<String, Value>,
    key: &str,
    label: &str,
    issues: &mut Vec<ParamIssue>,
) {
    match object.get(key) {
        None | Some(Value::Null) => {}
        Some(Value::Array(entries)) => {
            for (index, entry) in entries.iter().enumerate() {
                let path = format!("{key}[{index}]");
                let Value::Object(entry) = entry else {
                    issues.push(ParamIssue::new(
                        path,
                        format!("Each {label} must have a name and a value."),
                    ));
                    continue;
                };
                match entry.get("name") {
                    Some(Value::String(name)) if !name.trim().is_empty() => {}
                    Some(Value::String(_)) | None | Some(Value::Null) => {
                        issues.push(ParamIssue::new(
                            format!("{path}.name"),
                            format!("Enter a name for each {label}."),
                        ))
                    }
                    Some(_) => issues.push(ParamIssue::new(
                        format!("{path}.name"),
                        format!("Each {label} name must be text."),
                    )),
                }
                match entry.get("value") {
                    None
                    | Some(Value::Null)
                    | Some(Value::String(_))
                    | Some(Value::Number(_))
                    | Some(Value::Bool(_)) => {}
                    Some(_) => issues.push(ParamIssue::new(
                        format!("{path}.value"),
                        format!("Each {label} value must be text or a number."),
                    )),
                }
            }
        }
        Some(_) => issues.push(ParamIssue::new(
            key,
            format!("The {label} list is not valid."),
        )),
    }
}

fn check_credential(
    object: &Map<String, Value>,
    key: &str,
    label: &str,
    issues: &mut Vec<ParamIssue>,
) {
    match object.get(key) {
        Some(Value::String(id)) if !id.trim().is_empty() => {}
        _ => issues.push(ParamIssue::new(
            key,
            format!("Choose a {label} credential."),
        )),
    }
}

fn check_integer_range(
    object: &Map<String, Value>,
    key: &str,
    label: &str,
    min: u64,
    max: u64,
    issues: &mut Vec<ParamIssue>,
) {
    let requirement = if max == u64::MAX {
        format!("{label} must be a whole number of at least {min}.")
    } else {
        format!("{label} must be a whole number from {min} to {max}.")
    };
    match object.get(key) {
        None | Some(Value::Null) => {}
        Some(Value::Number(number)) => match number.as_u64() {
            Some(value) if value >= min && value <= max => {}
            _ => issues.push(ParamIssue::new(key, requirement)),
        },
        Some(_) => issues.push(ParamIssue::new(key, requirement)),
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(HttpNode::new());
}
