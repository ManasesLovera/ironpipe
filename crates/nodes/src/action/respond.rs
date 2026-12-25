//! The `action.respond` step.

use ironpipe_core::{
    Item, LogLevel, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup,
    NodeOutcome, NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, ResponseBody,
    SelectOption, TriggerResponse, async_trait,
};
use reqwest::header::{HeaderName, HeaderValue};
use serde_json::{Map, Value, json};

const DEFAULT_STATUS: u16 = 200;
const REDIRECT_STATUS: u16 = 302;

const BODY_JSON: &str = "json";
const BODY_TEXT: &str = "text";
const BODY_REDIRECT: &str = "redirect";
const BODY_EMPTY: &str = "empty";

/// Headers a workflow response may not set.
///
/// Connection headers could corrupt the HTTP exchange, `content-length` is
/// computed from the body, and `set-cookie` could alter the server's own cookies.
const BLOCKED_HEADERS: &[&str] = &[
    "connection",
    "content-length",
    "host",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "set-cookie",
    "set-cookie2",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

struct RespondNode {
    descriptor: NodeDescriptor,
}

impl RespondNode {
    fn new() -> Self {
        let status = ParamField::new("status", "Status code", ParamKind::Number)
            .default_value(json!(DEFAULT_STATUS))
            .help("HTTP status code, from 200 to 599.");

        let headers = ParamField::new("headers", "Headers", ParamKind::KeyValue)
            .default_value(json!([]))
            .expressions()
            .help(
                "Response headers. Names may repeat. Connection headers, Content-Length, \
                 and Set-Cookie are not allowed.",
            );

        let body_type = ParamField::new(
            "body_type",
            "Body",
            ParamKind::Select(vec![
                SelectOption {
                    value: BODY_JSON,
                    label: "JSON",
                },
                SelectOption {
                    value: BODY_TEXT,
                    label: "Text",
                },
                SelectOption {
                    value: BODY_REDIRECT,
                    label: "Redirect",
                },
                SelectOption {
                    value: BODY_EMPTY,
                    label: "Empty",
                },
            ]),
        )
        .required()
        .default_value(BODY_JSON);

        let body_json = ParamField::new("body_json", "JSON body", ParamKind::Json)
            .default_value(json!({}))
            .expressions()
            .show_when("body_type", vec![json!(BODY_JSON)])
            .help("Any JSON value.");

        let body_text = ParamField::new("body_text", "Text body", ParamKind::LongText)
            .default_value("")
            .expressions()
            .show_when("body_type", vec![json!(BODY_TEXT)]);

        let redirect_url = ParamField::new("redirect_url", "Redirect address", ParamKind::Text)
            .default_value("")
            .expressions()
            .show_when("body_type", vec![json!(BODY_REDIRECT)])
            .help("An http:// or https:// address, or a path starting with /.");

        Self {
            descriptor: NodeDescriptor {
                node_type: "action.respond",
                version: 1,
                name: "Respond",
                description: "Sends an HTTP response to the webhook that started the run.",
                group: NodeGroup::Action,
                icon: "send",
                inputs: vec![MAIN_PORT],
                params: vec![
                    status,
                    headers,
                    body_type,
                    body_json,
                    body_text,
                    redirect_url,
                ],
                safe_to_repeat: false,
            },
        }
    }
}

fn invalid_params(message: impl Into<String>) -> NodeError {
    NodeError::new("invalid_params", message)
}

fn value_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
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
            Some(Value::String(name)) if !name.trim().is_empty() => name.trim().to_owned(),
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

fn parse_status(params: &Map<String, Value>) -> Result<u16, NodeError> {
    match params.get("status") {
        None | Some(Value::Null) => Ok(DEFAULT_STATUS),
        Some(Value::Number(number)) => number
            .as_u64()
            .and_then(|value| u16::try_from(value).ok())
            .filter(|value| (200..=599).contains(value))
            .ok_or_else(|| {
                invalid_params("The status code must be a whole number from 200 to 599.")
            }),
        Some(other) => Err(invalid_params(format!(
            "The status code must be a whole number from 200 to 599, not {}.",
            value_kind(other)
        ))),
    }
}

fn parse_body_type(params: &Map<String, Value>) -> Result<&'static str, NodeError> {
    match params.get("body_type") {
        None | Some(Value::Null) => Ok(BODY_JSON),
        Some(Value::String(kind)) => match kind.as_str() {
            BODY_JSON => Ok(BODY_JSON),
            BODY_TEXT => Ok(BODY_TEXT),
            BODY_REDIRECT => Ok(BODY_REDIRECT),
            BODY_EMPTY => Ok(BODY_EMPTY),
            _ => Err(invalid_params(
                "Choose json, text, redirect, or empty for the response body.",
            )),
        },
        Some(other) => Err(invalid_params(format!(
            "The response body type must be a choice, not {}.",
            value_kind(other)
        ))),
    }
}

fn is_blocked_header(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    BLOCKED_HEADERS.contains(&lower.as_str())
}

fn validate_redirect(raw: &str) -> Result<String, NodeError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid_params("Enter a redirect address."));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(invalid_params(
            "The redirect address contains characters that cannot be sent.",
        ));
    }
    // Browsers treat `\` like `/` in URLs, so `/\evil.com` would leave the site
    // just like `//evil.com`. Refuse backslashes everywhere in redirect targets.
    if trimmed.contains('\\') {
        return Err(invalid_params(
            "The redirect address must not contain backslashes. Use one / for a path on this site.",
        ));
    }
    if trimmed.starts_with('/') {
        if trimmed.starts_with("//") {
            return Err(invalid_params(
                "Enter a path starting with one /, or an http:// or https:// address.",
            ));
        }
        return Ok(trimmed.to_owned());
    }
    let url = url::Url::parse(trimmed).map_err(|_| {
        invalid_params("Enter an http:// or https:// address, or a path starting with /.")
    })?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(invalid_params(
            "Enter an http:// or https:// address, or a path starting with /.",
        ));
    }
    Ok(trimmed.to_owned())
}

fn parse_redirect(params: &Map<String, Value>) -> Result<String, NodeError> {
    match params.get("redirect_url") {
        Some(Value::String(url)) => validate_redirect(url),
        Some(Value::Null) | None => validate_redirect(""),
        Some(other) => Err(invalid_params(format!(
            "The redirect address must be text, not {}.",
            value_kind(other)
        ))),
    }
}

fn parse_text_body(params: &Map<String, Value>) -> Result<String, NodeError> {
    match params.get("body_text") {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(other) => Err(invalid_params(format!(
            "The text body must be text, not {}.",
            value_kind(other)
        ))),
    }
}

struct ResponseParts {
    status: u16,
    headers: Vec<(String, String)>,
    body: ResponseBody,
}

fn build_response(
    ctx: &dyn NodeContext,
    params: &Map<String, Value>,
) -> Result<ResponseParts, NodeError> {
    let mut status = parse_status(params)?;
    let body_type = parse_body_type(params)?;

    let mut headers: Vec<(String, String)> = Vec::new();
    let mut has_content_type = false;
    for (name, value) in key_values(params.get("headers"), "header")? {
        if is_blocked_header(&name) {
            ctx.log(
                LogLevel::Warn,
                &format!("The response header {name} is not allowed and was not sent."),
            );
            continue;
        }
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| invalid_params("A response header name is not valid."))?;
        HeaderValue::from_str(&value).map_err(|_| {
            invalid_params(format!(
                "The value of the response header {name} is not valid."
            ))
        })?;
        if body_type == BODY_REDIRECT && header_name == reqwest::header::LOCATION {
            continue;
        }
        if header_name == reqwest::header::CONTENT_TYPE {
            has_content_type = true;
        }
        headers.push((name, value));
    }

    let (body, default_content_type) = match body_type {
        BODY_JSON => {
            let value = params.get("body_json").cloned().unwrap_or(Value::Null);
            (ResponseBody::Json(value), Some("application/json"))
        }
        BODY_TEXT => {
            let text = parse_text_body(params)?;
            (ResponseBody::Text(text), Some("text/plain; charset=utf-8"))
        }
        BODY_REDIRECT => {
            let url = parse_redirect(params)?;
            if status == DEFAULT_STATUS {
                status = REDIRECT_STATUS;
            }
            (ResponseBody::Redirect(url), None)
        }
        BODY_EMPTY => (ResponseBody::Empty, None),
        _ => {
            return Err(invalid_params(
                "Choose json, text, redirect, or empty for the response body.",
            ));
        }
    };

    if !has_content_type && let Some(content_type) = default_content_type {
        headers.push(("Content-Type".to_owned(), content_type.to_owned()));
    }

    Ok(ResponseParts {
        status,
        headers,
        body,
    })
}

#[async_trait]
impl Node for RespondNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let Some(object) = params.as_object() else {
            return issues;
        };
        if let Err(error) = parse_status(object) {
            issues.push(ParamIssue::new("status", error.message));
        }
        let body_type = match parse_body_type(object) {
            Ok(kind) => Some(kind),
            Err(error) => {
                issues.push(ParamIssue::new("body_type", error.message));
                None
            }
        };
        if body_type == Some(BODY_REDIRECT) {
            match object.get("redirect_url") {
                Some(Value::String(url)) if url.contains("{{") => {}
                Some(Value::String(url)) => {
                    if let Err(error) = validate_redirect(url) {
                        issues.push(ParamIssue::new("redirect_url", error.message));
                    }
                }
                None | Some(Value::Null) => {
                    issues.push(ParamIssue::new("redirect_url", "Enter a redirect address."));
                }
                Some(_) => {
                    issues.push(ParamIssue::new(
                        "redirect_url",
                        "The redirect address must be text.",
                    ));
                }
            }
        }
        if let Some(value) = object.get("headers")
            && !value.is_null()
        {
            match value {
                Value::Array(entries) => {
                    for (index, entry) in entries.iter().enumerate() {
                        let path = format!("headers[{index}]");
                        let Some(entry) = entry.as_object() else {
                            issues.push(ParamIssue::new(
                                path,
                                "Each header must have a name and a value.",
                            ));
                            continue;
                        };
                        match entry.get("name") {
                            Some(Value::String(name)) if !name.trim().is_empty() => {}
                            _ => issues.push(ParamIssue::new(
                                format!("{path}.name"),
                                "Enter a header name.",
                            )),
                        }
                        if let Some(value) = entry.get("value")
                            && scalar_text(value).is_none()
                        {
                            issues.push(ParamIssue::new(
                                format!("{path}.value"),
                                "The header value must be text or a number.",
                            ));
                        }
                    }
                }
                _ => issues.push(ParamIssue::new("headers", "The headers must be a list.")),
            }
        }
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
        let params = ctx.params(0).await?;
        let Some(object) = params.as_object() else {
            return Err(invalid_params("The response settings must be an object."));
        };
        let parts = build_response(ctx, object)?;
        let response = TriggerResponse {
            status: parts.status,
            headers: parts.headers,
            body: parts.body,
        };
        ctx.respond(response).await?;

        let items: Vec<Item> = input.get(MAIN_PORT).cloned().unwrap_or_default();
        let mut output = PortMap::new();
        output.insert(MAIN_PORT.to_owned(), items);
        Ok(NodeOutcome::Output(output))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(RespondNode::new());
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use ironpipe_core::{Item, NodeContext, NodeSpec, ParamKind, testkit::FakeContext};
    use serde_json::json;

    use super::*;

    fn node() -> RespondNode {
        RespondNode::new()
    }

    fn item(value: Value) -> Item {
        serde_json::from_value(json!({ "json": value })).unwrap()
    }

    fn input(items: Vec<Item>) -> PortMap {
        PortMap::from([(MAIN_PORT.to_owned(), items)])
    }

    fn context(params: Value, items: Vec<Item>) -> FakeContext {
        let node = node();
        FakeContext::builder(NodeSpec::new("respond", "action.respond").with_params(params))
            .descriptor(node.descriptor())
            .items(items)
            .build()
    }

    async fn run(ctx: &dyn NodeContext, items: Vec<Item>) -> Result<Vec<Item>, NodeError> {
        let outcome = node().execute(ctx, input(items)).await?;
        match outcome {
            NodeOutcome::Output(mut ports) => Ok(ports.remove(MAIN_PORT).unwrap_or_default()),
            NodeOutcome::Suspend(_) => panic!("the Respond step does not suspend"),
        }
    }

    fn field<'a>(descriptor: &'a NodeDescriptor, key: &str) -> &'a ParamField {
        descriptor
            .params
            .iter()
            .find(|field| field.key == key)
            .unwrap_or_else(|| panic!("missing field {key}"))
    }

    #[test]
    fn descriptor_has_the_expected_fields() {
        let node = node();
        let descriptor = node.descriptor();
        assert_eq!(descriptor.node_type, "action.respond");
        assert_eq!(descriptor.version, 1);
        assert_eq!(descriptor.name, "Respond");
        assert_eq!(descriptor.group, NodeGroup::Action);
        assert_eq!(descriptor.icon, "send");
        assert_eq!(descriptor.inputs, [MAIN_PORT]);
        assert!(!descriptor.safe_to_repeat);

        assert_eq!(field(descriptor, "status").kind, ParamKind::Number);
        assert_eq!(field(descriptor, "status").default, json!(200));
        assert_eq!(field(descriptor, "headers").kind, ParamKind::KeyValue);
        assert!(field(descriptor, "headers").expressions);
        let ParamKind::Select(bodies) = &field(descriptor, "body_type").kind else {
            panic!("body_type must be a select");
        };
        let values: Vec<&str> = bodies.iter().map(|option| option.value).collect();
        assert_eq!(values, ["json", "text", "redirect", "empty"]);
        assert_eq!(field(descriptor, "body_type").default, json!("json"));
        assert_eq!(field(descriptor, "body_json").kind, ParamKind::Json);
        assert_eq!(field(descriptor, "body_text").kind, ParamKind::LongText);
        assert_eq!(field(descriptor, "redirect_url").kind, ParamKind::Text);
        assert_eq!(
            field(descriptor, "redirect_url")
                .show_when
                .as_ref()
                .map(|condition| condition.key),
            Some("body_type")
        );
    }

    #[tokio::test]
    async fn responds_with_json_and_passes_items_through() {
        let items = vec![item(json!({ "id": 7 }))];
        let ctx = context(
            json!({
                "status": 201,
                "headers": [{ "name": "X-Trace", "value": "abc" }],
                "body_type": "json",
                "body_json": { "ok": true },
            }),
            items.clone(),
        );
        let output = run(&ctx, items.clone()).await.unwrap();
        assert_eq!(output, items);
        let responses = ctx.responses();
        assert_eq!(responses.len(), 1);
        let response = &responses[0];
        assert_eq!(response.status, 201);
        assert!(
            response
                .headers
                .contains(&("X-Trace".to_owned(), "abc".to_owned()))
        );
        assert!(
            response
                .headers
                .contains(&("Content-Type".to_owned(), "application/json".to_owned()))
        );
        assert_eq!(response.body, ResponseBody::Json(json!({ "ok": true })));
    }

    #[tokio::test]
    async fn responds_with_text_and_empty_bodies() {
        let items = vec![item(json!({}))];
        let ctx = context(
            json!({
                "status": 202,
                "headers": [{ "name": "Content-Type", "value": "text/csv" }],
                "body_type": "text",
                "body_text": "a,b",
            }),
            items.clone(),
        );
        run(&ctx, items.clone()).await.unwrap();
        let response = ctx.responses().remove(0);
        assert_eq!(response.status, 202);
        assert_eq!(response.body, ResponseBody::Text("a,b".to_owned()));
        assert!(
            response
                .headers
                .contains(&("Content-Type".to_owned(), "text/csv".to_owned()))
        );
        assert_eq!(
            response
                .headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                .count(),
            1
        );

        let ctx = context(
            json!({ "status": 204, "body_type": "empty" }),
            items.clone(),
        );
        run(&ctx, items).await.unwrap();
        let response = ctx.responses().remove(0);
        assert_eq!(response.status, 204);
        assert_eq!(response.body, ResponseBody::Empty);
        assert!(
            !response
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        );
    }

    #[tokio::test]
    async fn redirect_defaults_to_found_and_keeps_explicit_status() {
        let items = vec![item(json!({}))];
        let ctx = context(
            json!({ "body_type": "redirect", "redirect_url": "https://example.com/next" }),
            items.clone(),
        );
        run(&ctx, items.clone()).await.unwrap();
        let response = ctx.responses().remove(0);
        assert_eq!(response.status, 302);
        assert_eq!(
            response.body,
            ResponseBody::Redirect("https://example.com/next".to_owned())
        );
        assert!(
            !response
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("location"))
        );

        let ctx = context(
            json!({
                "status": 307,
                "headers": [{ "name": "Location", "value": "https://evil.example" }],
                "body_type": "redirect",
                "redirect_url": "/thanks",
            }),
            items,
        );
        run(&ctx, vec![item(json!({}))]).await.unwrap();
        let response = ctx.responses().remove(0);
        assert_eq!(response.status, 307);
        assert_eq!(response.body, ResponseBody::Redirect("/thanks".to_owned()));
        assert!(
            !response
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("location"))
        );
    }

    #[tokio::test]
    async fn blocks_unsafe_headers_and_logs_a_warning() {
        let items = vec![item(json!({}))];
        let ctx = context(
            json!({
                "body_type": "text",
                "body_text": "hello",
                "headers": [
                    { "name": "Set-Cookie", "value": "ironpipe_session=evil" },
                    { "name": "Content-Length", "value": "999" },
                    { "name": "Transfer-Encoding", "value": "chunked" },
                    { "name": "Connection", "value": "close" },
                    { "name": "X-Ok", "value": "yes" }
                ],
            }),
            items.clone(),
        );
        run(&ctx, items).await.unwrap();
        let response = ctx.responses().remove(0);
        for blocked in [
            "set-cookie",
            "content-length",
            "transfer-encoding",
            "connection",
        ] {
            assert!(
                !response
                    .headers
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(blocked)),
                "{blocked} must be blocked"
            );
        }
        assert!(
            response
                .headers
                .contains(&("X-Ok".to_owned(), "yes".to_owned()))
        );
        let warnings: Vec<_> = ctx
            .logs()
            .into_iter()
            .filter(|entry| entry.level == LogLevel::Warn)
            .collect();
        assert_eq!(warnings.len(), 4);
        assert!(
            warnings
                .iter()
                .all(|entry| !entry.message.contains("ironpipe_session"))
        );
    }

    #[tokio::test]
    async fn rejects_invalid_response_settings() {
        let items = vec![item(json!({}))];
        for (params, expected) in [
            (json!({ "status": 99 }), "status code"),
            (json!({ "status": 600 }), "status code"),
            (json!({ "status": "200" }), "status code"),
            (json!({ "body_type": "html" }), "json, text, redirect"),
            (
                json!({ "body_type": "redirect", "redirect_url": "" }),
                "redirect address",
            ),
            (
                json!({ "body_type": "redirect", "redirect_url": "javascript:alert(1)" }),
                "http:// or https://",
            ),
            (
                json!({ "body_type": "redirect", "redirect_url": "//evil.example" }),
                "one /",
            ),
            (
                json!({ "body_type": "redirect", "redirect_url": "/\\evil.example" }),
                "backslash",
            ),
            (
                json!({ "body_type": "redirect", "redirect_url": "/\\\\evil.example" }),
                "backslash",
            ),
            (
                json!({
                    "body_type": "redirect",
                    "redirect_url": "https://example.com\\@evil.example"
                }),
                "backslash",
            ),
            (
                json!({ "headers": [{ "name": "Bad Header", "value": "x" }] }),
                "header name",
            ),
            (
                json!({ "headers": [{ "name": "X-Test", "value": "a\nb" }] }),
                "not valid",
            ),
            (json!({ "body_type": "text", "body_text": 5 }), "text body"),
        ] {
            let ctx = context(params.clone(), items.clone());
            let error = run(&ctx, items.clone()).await.expect_err("must fail");
            assert!(
                error.message.to_ascii_lowercase().contains(expected),
                "{params}: {}",
                error.message
            );
            assert!(ctx.responses().is_empty());
        }
    }

    #[test]
    fn redirect_validation_rejects_protocol_relative_and_backslash_targets() {
        let node = node();
        for url in ["//evil.example", "/\\evil.example", "/\\\\evil.example"] {
            let issues = node.validate(&json!({
                "body_type": "redirect",
                "redirect_url": url,
            }));
            assert!(
                issues.iter().any(|issue| issue.path == "redirect_url"),
                "{url}: {issues:?}"
            );
        }
        for url in ["/thanks", "https://example.com/ok"] {
            assert!(
                node.validate(&json!({
                    "body_type": "redirect",
                    "redirect_url": url,
                }))
                .is_empty(),
                "{url} should be allowed"
            );
        }
    }

    #[test]
    fn validation_reports_status_redirect_and_header_problems() {
        let node = node();
        let valid = json!({
            "status": 200,
            "headers": [{ "name": "X-Test", "value": "yes" }],
            "body_type": "json",
            "body_json": {}
        });
        assert!(node.validate(&valid).is_empty());

        let issues = node.validate(&json!({
            "status": 700,
            "body_type": "redirect",
            "redirect_url": "",
            "headers": [{ "name": "", "value": {} }]
        }));
        let paths: Vec<&str> = issues.iter().map(|issue| issue.path.as_str()).collect();
        assert!(paths.contains(&"status"));
        assert!(paths.contains(&"redirect_url"));
        assert!(paths.iter().any(|path| path.starts_with("headers")));

        assert!(
            node.validate(&json!({
                "body_type": "redirect",
                "redirect_url": "{{ $json.url }}"
            }))
            .is_empty()
        );
    }
}
