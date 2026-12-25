//! The `action.telegram` step.
//!
//! Sends text to a Telegram chat through the Bot API. Long text is split at word
//! boundaries into messages of at most 4096 UTF-16 code units. Bot tokens never
//! appear in errors, logs, or request addresses stored anywhere.

use std::{collections::HashMap, time::Duration};

use ironpipe_core::{
    Item, JsonMap, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, Secret, SelectOption, async_trait,
};
use reqwest::Url;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

/// Default Telegram Bot API address.
const DEFAULT_API_BASE: &str = "https://api.telegram.org";
/// Telegram's limit for `sendMessage` text, counted in UTF-16 code units.
const MAX_MESSAGE_UNITS: usize = 4096;
/// Most buttons accepted in one message.
const MAX_BUTTONS: usize = 100;
/// Most bytes read from a Bot API answer.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// How long one Bot API request may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How many times one chunk is retried after Telegram asks to wait.
const MAX_RATE_LIMIT_RETRIES: u32 = 5;
/// Longest wait honoured from Telegram's `retry_after`.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(60);
/// Wait used when a rate-limit answer has no `retry_after`.
const DEFAULT_RETRY_WAIT: Duration = Duration::from_secs(1);
/// Longest diagnostic text kept in an error.
const MAX_DIAGNOSTIC_CHARS: usize = 300;

const PARSE_NONE: &str = "none";
const PARSE_HTML: &str = "html";
const PARSE_MARKDOWN: &str = "markdown";
const PARSE_MARKDOWN_V2: &str = "markdown_v2";

fn api_base() -> String {
    match std::env::var("IRONPIPE_TELEGRAM_API_BASE") {
        Ok(value) if !value.trim().is_empty() => value.trim().to_owned(),
        _ => DEFAULT_API_BASE.to_owned(),
    }
}

fn descriptor() -> NodeDescriptor {
    let params = vec![
        ParamField::new(
            "credential",
            "Bot credential",
            ParamKind::Credential("telegram"),
        )
        .required()
        .help("The Telegram bot credential that sends the message."),
        ParamField::new("chat_id", "Chat ID", ParamKind::Text)
            .required()
            .expressions()
            .help("Numeric chat ID, or @channelusername, such as {{ $json.chat_id }}."),
        ParamField::new("text", "Message", ParamKind::LongText)
            .required()
            .expressions()
            .help("The text to send. Long text is split into several messages."),
        ParamField::new(
            "parse_mode",
            "Formatting",
            ParamKind::Select(vec![
                SelectOption {
                    value: PARSE_NONE,
                    label: "Plain text",
                },
                SelectOption {
                    value: PARSE_HTML,
                    label: "HTML",
                },
                SelectOption {
                    value: PARSE_MARKDOWN,
                    label: "Markdown",
                },
                SelectOption {
                    value: PARSE_MARKDOWN_V2,
                    label: "MarkdownV2",
                },
            ]),
        )
        .required()
        .default_value(PARSE_NONE)
        .help("How Telegram should format the message text."),
        ParamField::new(
            "reply_to_message_id",
            "Reply to message ID",
            ParamKind::Text,
        )
        .expressions()
        .help("Message ID to reply to. Leave empty to send a new message."),
        ParamField::new(
            "buttons",
            "Buttons",
            ParamKind::List(vec![
                ParamField::new("text", "Button text", ParamKind::Text)
                    .required()
                    .expressions(),
                ParamField::new("url", "URL", ParamKind::Text)
                    .required()
                    .expressions()
                    .help("Address opened by the button."),
            ]),
        )
        .default_value(json!([]))
        .help("Link buttons shown below the message, one per row."),
    ];
    NodeDescriptor {
        node_type: "action.telegram",
        version: 1,
        name: "Telegram",
        description: "Send a Telegram message.",
        group: NodeGroup::Action,
        icon: "send",
        inputs: vec![MAIN_PORT],
        params,
        safe_to_repeat: false,
    }
}

struct TelegramNode {
    descriptor: NodeDescriptor,
    base_url: String,
}

impl TelegramNode {
    fn new() -> Self {
        Self {
            descriptor: descriptor(),
            base_url: api_base(),
        }
    }

    #[cfg(test)]
    fn with_base_url(base_url: impl Into<String>) -> Self {
        Self {
            descriptor: descriptor(),
            base_url: base_url.into(),
        }
    }
}

fn invalid_params(message: impl Into<String>) -> NodeError {
    NodeError::new("invalid_params", message)
}

fn credential_error(message: impl Into<String>) -> NodeError {
    NodeError::new("invalid_credential", message)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn redact_token(message: &str, token: &str) -> String {
    if token.is_empty() {
        return truncate_chars(message, MAX_DIAGNOSTIC_CHARS);
    }
    let mut redacted = message.replace(&format!("bot{token}"), "[redacted]");
    redacted = redacted.replace(token, "[redacted]");
    truncate_chars(&redacted, MAX_DIAGNOSTIC_CHARS)
}

fn parse_buttons(params: &Map<String, Value>) -> Result<Vec<(String, String)>, NodeError> {
    let buttons = match params.get("buttons") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => return Err(invalid_params("The buttons must be a list.")),
    };
    if buttons.len() > MAX_BUTTONS {
        return Err(invalid_params(format!(
            "Use at most {MAX_BUTTONS} buttons in one message."
        )));
    }
    let mut parsed = Vec::with_capacity(buttons.len());
    for (index, entry) in buttons.iter().enumerate() {
        let position = index + 1;
        let Some(object) = entry.as_object() else {
            return Err(invalid_params(format!(
                "Button {position} must have text and a URL."
            )));
        };
        let text = match object.get("text") {
            Some(Value::String(text)) if !text.trim().is_empty() => text.clone(),
            _ => {
                return Err(invalid_params(format!("Enter text for button {position}.")));
            }
        };
        let url = match object.get("url") {
            Some(Value::String(url)) => url.trim(),
            _ => {
                return Err(invalid_params(format!(
                    "Enter a URL for button {position}."
                )));
            }
        };
        if !is_valid_button_url(url) {
            return Err(invalid_params(format!(
                "The URL of button {position} must start with http:// or https://."
            )));
        }
        parsed.push((text, url.to_owned()));
    }
    Ok(parsed)
}

fn is_valid_button_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    (url.scheme() == "http" || url.scheme() == "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

fn parse_mode_name(raw: &str) -> Result<Option<&'static str>, NodeError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | PARSE_NONE | "plain" | "plain text" => Ok(None),
        PARSE_HTML => Ok(Some("HTML")),
        PARSE_MARKDOWN => Ok(Some("Markdown")),
        PARSE_MARKDOWN_V2 | "markdownv2" => Ok(Some("MarkdownV2")),
        _ => Err(invalid_params(
            "Choose plain text, HTML, Markdown, or MarkdownV2 for formatting.",
        )),
    }
}

fn parse_chat_id(params: &Map<String, Value>) -> Result<Value, NodeError> {
    match params.get("chat_id") {
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(invalid_params("Enter the chat ID."));
            }
            if let Ok(id) = trimmed.parse::<i64>() {
                return Ok(json!(id));
            }
            if trimmed.starts_with('@')
                && trimmed.len() > 1
                && !trimmed.chars().any(char::is_whitespace)
                && !trimmed.chars().any(char::is_control)
            {
                return Ok(Value::String(trimmed.to_owned()));
            }
            Err(invalid_params(
                "Enter a numeric chat ID or an @channelusername.",
            ))
        }
        Some(Value::Number(number)) if number.as_i64().is_some() => {
            Ok(Value::Number(number.clone()))
        }
        _ => Err(invalid_params(
            "Enter a numeric chat ID or an @channelusername.",
        )),
    }
}

fn parse_reply_to(params: &Map<String, Value>) -> Result<Option<i64>, NodeError> {
    match params.get("reply_to_message_id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .map(Some)
                .ok_or_else(|| {
                    invalid_params("The reply message ID must be a whole number greater than 0.")
                })
        }
        Some(Value::Number(number)) => {
            number
                .as_i64()
                .filter(|id| *id > 0)
                .map(Some)
                .ok_or_else(|| {
                    invalid_params("The reply message ID must be a whole number greater than 0.")
                })
        }
        Some(_) => Err(invalid_params(
            "The reply message ID must be a whole number greater than 0.",
        )),
    }
}

struct ParsedMessage {
    credential_id: String,
    chat_id: Value,
    text: String,
    parse_mode: Option<&'static str>,
    reply_to_message_id: Option<i64>,
    buttons: Vec<(String, String)>,
}

fn parse_params(params: &Value) -> Result<ParsedMessage, NodeError> {
    let Some(object) = params.as_object() else {
        return Err(invalid_params("The step parameters must be an object."));
    };
    let credential_id = match object.get("credential") {
        Some(Value::String(id)) if !id.trim().is_empty() => id.trim().to_owned(),
        _ => {
            return Err(invalid_params(
                "Choose a Telegram bot credential for this step.",
            ));
        }
    };
    let chat_id = parse_chat_id(object)?;
    let text = match object.get("text") {
        Some(Value::String(text)) => text.clone(),
        _ => return Err(invalid_params("The message text must be text.")),
    };
    if text.trim().is_empty() {
        return Err(invalid_params("Enter the message text."));
    }
    let parse_mode = match object.get("parse_mode") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => parse_mode_name(raw)?,
        Some(_) => {
            return Err(invalid_params(
                "Choose plain text, HTML, Markdown, or MarkdownV2 for formatting.",
            ));
        }
    };
    let reply_to_message_id = parse_reply_to(object)?;
    let buttons = parse_buttons(object)?;
    Ok(ParsedMessage {
        credential_id,
        chat_id,
        text,
        parse_mode,
        reply_to_message_id,
        buttons,
    })
}

fn formatted_too_long() -> NodeError {
    NodeError::new(
        "telegram_message_too_long",
        format!(
            "Formatted Telegram messages can be at most {MAX_MESSAGE_UNITS} characters and \
             cannot be split safely. Shorten the message or choose plain text so it can be sent \
             in several parts."
        ),
    )
}

fn formatted_message_in_validate(object: &Map<String, Value>) -> bool {
    let parsed = match object.get("parse_mode") {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(raw)) if raw.contains("{{") => return false,
        Some(Value::String(raw)) => parse_mode_name(raw).ok(),
        Some(_) => None,
    };
    matches!(parsed, Some(Some(_)))
}

/// Splits plain text into chunks of at most `limit` UTF-16 code units without breaking a
/// character. Prefers a newline, then other whitespace, and never sends a blank chunk.
fn split_message(text: &str, limit: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let limit = limit.max(1);
    let mut chunks = Vec::new();
    let mut remaining = text;
    while !remaining.is_empty() {
        let mut units = 0usize;
        let mut end = 0usize;
        let mut last_newline: Option<usize> = None;
        let mut last_space: Option<usize> = None;
        let mut first_char_end = 0usize;
        for (index, ch) in remaining.char_indices() {
            let width = ch.len_utf16();
            let after = index + ch.len_utf8();
            if first_char_end == 0 {
                first_char_end = after;
            }
            if units + width > limit {
                break;
            }
            units += width;
            end = after;
            if ch == '\n' {
                last_newline = Some(after);
            } else if ch.is_whitespace() {
                last_space = Some(after);
            }
        }
        if end == 0 {
            // The limit is smaller than one character. Keep the character intact.
            end = first_char_end;
        }
        let split_at = if end >= remaining.len() {
            remaining.len()
        } else if let Some(boundary) = last_newline.or(last_space) {
            boundary
        } else {
            end
        };
        let chunk = &remaining[..split_at];
        if !chunk.trim().is_empty() {
            chunks.push(chunk.to_owned());
        }
        remaining = &remaining[split_at..];
    }
    chunks
}

fn parse_base_url(raw: &str) -> Result<Url, NodeError> {
    let url = Url::parse(raw.trim())
        .map_err(|_| NodeError::new("telegram_config", "The Telegram API address is not valid."))?;
    if (url.scheme() != "http" && url.scheme() != "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(NodeError::new(
            "telegram_config",
            "The Telegram API address is not valid.",
        ));
    }
    Ok(url)
}

fn endpoint(base: &Url, token: &Secret, method: &str) -> Result<Url, NodeError> {
    let mut url = base.clone();
    {
        let mut segments = url.path_segments_mut().map_err(|()| {
            NodeError::new("telegram_config", "The Telegram API address is not valid.")
        })?;
        segments.pop_if_empty();
        segments.push(&format!("bot{}", token.expose()));
        segments.push(method);
    }
    Ok(url)
}

fn transport_error(error: reqwest::Error, token: &str) -> NodeError {
    let timed_out = error.is_timeout();
    let detail = redact_token(&error.without_url().to_string(), token);
    if timed_out {
        NodeError::new(
            "telegram_timeout",
            "Telegram did not answer in time. Try again.",
        )
        .retryable()
    } else if detail.trim().is_empty() {
        NodeError::new(
            "telegram_unreachable",
            "Could not reach Telegram. Try again.",
        )
        .retryable()
    } else {
        NodeError::new(
            "telegram_unreachable",
            format!("Could not reach Telegram: {}", detail.trim()),
        )
        .retryable()
    }
}

fn retry_after_from(parsed: Option<&Value>, description: &str) -> Option<Duration> {
    if let Some(seconds) = parsed
        .and_then(|value| value.pointer("/parameters/retry_after"))
        .and_then(Value::as_u64)
    {
        return Some(Duration::from_secs(seconds));
    }
    let lower = description.to_ascii_lowercase();
    let marker = "retry after";
    let index = lower.find(marker)?;
    let rest = lower[index + marker.len()..].trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<u64>().ok().map(Duration::from_secs)
}

fn api_error(status: u16, parsed: Option<&Value>, token: &str) -> NodeError {
    let description = parsed
        .and_then(|value| value.get("description"))
        .and_then(Value::as_str)
        .map(|text| redact_token(text, token))
        .unwrap_or_default();
    let code = parsed
        .and_then(|value| value.get("error_code"))
        .and_then(Value::as_u64)
        .and_then(|code| u16::try_from(code).ok())
        .unwrap_or(status);
    let description = description.trim();
    match code {
        401 | 404 => NodeError::new(
            "telegram_unauthorized",
            "Telegram rejected the bot token. Check the bot token in the credential.",
        ),
        409 => NodeError::new(
            "telegram_conflict",
            if description.is_empty() {
                "Telegram refused the message because of a conflict.".to_owned()
            } else {
                format!("Telegram refused the message because of a conflict: {description}")
            },
        ),
        429 => {
            let wait = retry_after_from(parsed, description);
            let message = match wait {
                Some(wait) => format!(
                    "Telegram is rate limiting this bot. Wait {} seconds and try again.",
                    wait.as_secs()
                ),
                None => "Telegram is rate limiting this bot. Try again later.".to_owned(),
            };
            let mut error = NodeError::new("telegram_rate_limited", message).retryable();
            if let Some(wait) = wait {
                error = error.with_retry_after(wait);
            }
            error
        }
        500..=599 => NodeError::new(
            "telegram_unavailable",
            format!("Telegram returned HTTP {code}. Try again later."),
        )
        .retryable(),
        _ => NodeError::new(
            "telegram_rejected",
            if description.is_empty() {
                format!("Telegram rejected the message with HTTP {status}.")
            } else {
                format!("Telegram rejected the message: {description}")
            },
        ),
    }
}

async fn send_message(
    http: &reqwest::Client,
    base: &Url,
    token: &Secret,
    body: &Value,
    cancel: &CancellationToken,
) -> Result<i64, NodeError> {
    let url = endpoint(base, token, "sendMessage")?;
    let token_text = token.expose().to_owned();
    let request = http
        .post(url)
        .timeout(REQUEST_TIMEOUT)
        .json(body)
        .build()
        .map_err(|_| {
            NodeError::new(
                "telegram_request",
                "The Telegram request could not be built.",
            )
        })?;
    let work = async {
        let mut response = http
            .execute(request)
            .await
            .map_err(|error| transport_error(error, &token_text))?;
        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        if let Some(length) = response.content_length()
            && length > MAX_RESPONSE_BYTES as u64
        {
            return Err(NodeError::new(
                "telegram_response_too_large",
                "Telegram sent a response that is too large.",
            ));
        }
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| transport_error(error, &token_text))?
        {
            if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(NodeError::new(
                    "telegram_response_too_large",
                    "Telegram sent a response that is too large.",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        interpret_send_answer(status, &bytes, &token_text)
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(NodeError::new("cancelled", "The Telegram message was cancelled.")),
        result = work => result,
    }
}

fn retry_wait(retry_after: Option<Duration>) -> Duration {
    retry_after
        .unwrap_or(DEFAULT_RETRY_WAIT)
        .min(MAX_RETRY_WAIT)
}

async fn wait_for_retry(delay: Duration, cancel: &CancellationToken) -> bool {
    if cancel.is_cancelled() {
        return false;
    }
    if delay.is_zero() {
        tokio::task::yield_now().await;
        return !cancel.is_cancelled();
    }
    tokio::select! {
        biased;
        _ = cancel.cancelled() => false,
        _ = tokio::time::sleep(delay) => true,
    }
}

async fn send_chunk_with_retry(
    http: &reqwest::Client,
    base: &Url,
    token: &Secret,
    body: &Value,
    cancel: &CancellationToken,
) -> Result<i64, NodeError> {
    let mut retries = 0u32;
    loop {
        if cancel.is_cancelled() {
            return Err(NodeError::new(
                "cancelled",
                "The Telegram message was cancelled.",
            ));
        }
        match send_message(http, base, token, body, cancel).await {
            Ok(message_id) => return Ok(message_id),
            Err(error)
                if error.code == "telegram_rate_limited" && retries < MAX_RATE_LIMIT_RETRIES =>
            {
                retries += 1;
                if !wait_for_retry(retry_wait(error.retry_after), cancel).await {
                    return Err(NodeError::new(
                        "cancelled",
                        "The Telegram message was cancelled.",
                    ));
                }
            }
            Err(error) => return Err(error),
        }
    }
}

fn interpret_send_answer(status: u16, bytes: &[u8], token: &str) -> Result<i64, NodeError> {
    let parsed: Option<Value> = serde_json::from_slice(bytes).ok();
    let ok = parsed
        .as_ref()
        .and_then(|value| value.get("ok"))
        .and_then(Value::as_bool);
    if (200..300).contains(&status) && ok == Some(true) {
        return parsed
            .as_ref()
            .and_then(|value| value.pointer("/result/message_id"))
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                NodeError::new(
                    "telegram_invalid_response",
                    "Telegram sent an unexpected response.",
                )
            });
    }
    Err(api_error(status, parsed.as_ref(), token))
}

fn output_item(chat_id: &Value, message_ids: &[i64]) -> Item {
    let first = message_ids.first().copied().unwrap_or_default();
    let map: JsonMap = json!({
        "ok": true,
        "chat_id": chat_id,
        "message_id": first,
        "message_ids": message_ids,
    })
    .as_object()
    .cloned()
    .unwrap_or_default();
    Item::new(map)
}

async fn token_for(
    ctx: &dyn NodeContext,
    credential_id: &str,
    cache: &mut HashMap<String, Secret>,
) -> Result<Secret, NodeError> {
    if let Some(token) = cache.get(credential_id) {
        return Ok(token.clone());
    }
    let credential = ctx.credential(credential_id).await?;
    if credential.credential_type != "telegram" {
        return Err(credential_error(
            "Choose a Telegram bot credential for this step.",
        ));
    }
    let raw = credential
        .field("token")
        .ok_or_else(|| credential_error("The Telegram credential is missing its bot token."))?;
    if raw.is_empty() {
        return Err(credential_error("Enter the bot token in the credential."));
    }
    if raw
        .chars()
        .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_')))
    {
        return Err(credential_error(
            "The bot token contains characters that cannot be sent.",
        ));
    }
    let token = Secret::new(raw.to_owned());
    cache.insert(credential_id.to_owned(), token.clone());
    Ok(token)
}

#[async_trait]
impl Node for TelegramNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let Some(object) = params.as_object() else {
            return issues;
        };
        match object.get("chat_id") {
            None | Some(Value::Null) => {
                issues.push(ParamIssue::new("chat_id", "Enter the chat ID."));
            }
            Some(Value::String(raw)) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    issues.push(ParamIssue::new("chat_id", "Enter the chat ID."));
                } else if !trimmed.contains("{{")
                    && trimmed.parse::<i64>().is_err()
                    && !(trimmed.starts_with('@')
                        && trimmed.len() > 1
                        && !trimmed.chars().any(char::is_whitespace))
                {
                    issues.push(ParamIssue::new(
                        "chat_id",
                        "Enter a numeric chat ID or an @channelusername.",
                    ));
                }
            }
            Some(_) => issues.push(ParamIssue::new(
                "chat_id",
                "Enter a numeric chat ID or an @channelusername.",
            )),
        }
        match object.get("text") {
            None | Some(Value::Null) => {
                issues.push(ParamIssue::new("text", "Enter the message text."));
            }
            Some(Value::String(text)) => {
                if text.trim().is_empty() && !text.contains("{{") {
                    issues.push(ParamIssue::new("text", "Enter the message text."));
                }
            }
            Some(_) => issues.push(ParamIssue::new("text", "The message text must be text.")),
        }
        if formatted_message_in_validate(object)
            && let Some(Value::String(text)) = object.get("text")
            && !text.contains("{{")
            && text.encode_utf16().count() > MAX_MESSAGE_UNITS
        {
            issues.push(ParamIssue::new(
                "text",
                format!(
                    "Formatted messages can be at most {MAX_MESSAGE_UNITS} characters. \
                     Shorten the message or choose plain text so it can be split."
                ),
            ));
        }
        match object.get("parse_mode") {
            None | Some(Value::Null) => {}
            Some(Value::String(raw)) if raw.contains("{{") => {}
            Some(Value::String(raw))
                if matches!(
                    raw.trim().to_ascii_lowercase().as_str(),
                    "" | PARSE_NONE
                        | "plain"
                        | "plain text"
                        | PARSE_HTML
                        | PARSE_MARKDOWN
                        | PARSE_MARKDOWN_V2
                        | "markdownv2"
                ) => {}
            Some(_) => issues.push(ParamIssue::new(
                "parse_mode",
                "Choose plain text, HTML, Markdown, or MarkdownV2 for formatting.",
            )),
        }
        match object.get("reply_to_message_id") {
            None | Some(Value::Null) => {}
            Some(Value::String(raw)) => {
                let trimmed = raw.trim();
                if !trimmed.is_empty() && !trimmed.contains("{{") && trimmed.parse::<i64>().is_err()
                {
                    issues.push(ParamIssue::new(
                        "reply_to_message_id",
                        "Use a whole message ID or leave empty.",
                    ));
                }
            }
            Some(_) => issues.push(ParamIssue::new(
                "reply_to_message_id",
                "Use a whole message ID or leave empty.",
            )),
        }
        match object.get("buttons") {
            None | Some(Value::Null) => {}
            Some(Value::Array(buttons)) => {
                if buttons.len() > MAX_BUTTONS {
                    issues.push(ParamIssue::new(
                        "buttons",
                        format!("Use at most {MAX_BUTTONS} buttons in one message."),
                    ));
                }
                for (index, entry) in buttons.iter().enumerate() {
                    let Some(button) = entry.as_object() else {
                        issues.push(ParamIssue::new(
                            format!("buttons[{index}]"),
                            "Each button needs text and a URL.",
                        ));
                        continue;
                    };
                    match button.get("text") {
                        Some(Value::String(text))
                            if !text.trim().is_empty() || text.contains("{{") => {}
                        _ => issues.push(ParamIssue::new(
                            format!("buttons[{index}].text"),
                            "Enter the button text.",
                        )),
                    }
                    match button.get("url") {
                        Some(Value::String(url)) if url.contains("{{") => {}
                        Some(Value::String(url)) if is_valid_button_url(url.trim()) => {}
                        _ => issues.push(ParamIssue::new(
                            format!("buttons[{index}].url"),
                            "Enter a URL that starts with http:// or https://.",
                        )),
                    }
                }
            }
            Some(_) => issues.push(ParamIssue::new("buttons", "The buttons must be a list.")),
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
        let items: Vec<Item> = input.into_values().flatten().collect();
        if items.is_empty() {
            return Ok(NodeOutcome::Output(PortMap::from([(
                MAIN_PORT.to_owned(),
                Vec::new(),
            )])));
        }
        let base = parse_base_url(&self.base_url)?;
        let mut tokens: HashMap<String, Secret> = HashMap::new();
        let mut output = Vec::with_capacity(items.len());
        let mut sent_ids: Vec<i64> = Vec::new();
        for index in 0..items.len() {
            if ctx.cancelled().is_cancelled() {
                return Err(NodeError::new(
                    "cancelled",
                    "The Telegram message was cancelled.",
                ));
            }
            let params = ctx.params(index).await?;
            let parsed = parse_params(&params)?;
            if parsed.parse_mode.is_some() && parsed.text.encode_utf16().count() > MAX_MESSAGE_UNITS
            {
                return Err(formatted_too_long());
            }
            let token = token_for(ctx, &parsed.credential_id, &mut tokens).await?;
            let chunks = split_message(&parsed.text, MAX_MESSAGE_UNITS);
            if chunks.is_empty() {
                return Err(invalid_params("Enter the message text."));
            }
            let mut message_ids = Vec::with_capacity(chunks.len());
            for (chunk_index, chunk) in chunks.iter().enumerate() {
                let mut body = Map::new();
                body.insert("chat_id".into(), parsed.chat_id.clone());
                body.insert("text".into(), Value::String(chunk.clone()));
                if let Some(mode) = parsed.parse_mode {
                    body.insert("parse_mode".into(), Value::String(mode.to_owned()));
                }
                if chunk_index == 0
                    && let Some(reply) = parsed.reply_to_message_id
                {
                    body.insert("reply_to_message_id".into(), json!(reply));
                }
                if chunk_index + 1 == chunks.len() && !parsed.buttons.is_empty() {
                    let rows: Vec<Value> = parsed
                        .buttons
                        .iter()
                        .map(|(text, url)| json!([{ "text": text, "url": url }]))
                        .collect();
                    body.insert("reply_markup".into(), json!({ "inline_keyboard": rows }));
                }
                match send_chunk_with_retry(
                    ctx.http(),
                    &base,
                    &token,
                    &Value::Object(body),
                    ctx.cancelled(),
                )
                .await
                {
                    Ok(message_id) => {
                        message_ids.push(message_id);
                        sent_ids.push(message_id);
                    }
                    Err(error) => {
                        if sent_ids.is_empty() {
                            return Err(error);
                        }
                        let sent = sent_ids.clone();
                        return Err(NodeError::new(
                            error.code,
                            format!(
                                "{} {} message(s) were already sent, so the step is not retried \
                                 automatically. Check the chat before trying again.",
                                error.message,
                                sent.len()
                            ),
                        )
                        .with_details(json!({ "sent_message_ids": sent })));
                    }
                }
            }
            output.push(output_item(&parsed.chat_id, &message_ids));
        }
        Ok(NodeOutcome::Output(PortMap::from([(
            MAIN_PORT.to_owned(),
            output,
        )])))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(TelegramNode::new());
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex},
    };

    use ironpipe_core::{Credential, CredentialId};
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    use super::*;
    use ironpipe_core::testkit::FakeContext;

    const TOKEN: &str = "123456:step_SECRET-token";

    fn item(value: Value) -> Item {
        Item::new(value.as_object().unwrap().clone())
    }

    fn input(items: Vec<Item>) -> PortMap {
        PortMap::from([(MAIN_PORT.to_owned(), items)])
    }

    fn spec(params: Value) -> ironpipe_core::NodeSpec {
        ironpipe_core::NodeSpec::new("send", "action.telegram").with_params(params)
    }

    fn context(
        node: &TelegramNode,
        params: Value,
        items: Vec<Item>,
        credential_type: &str,
        token: &str,
    ) -> FakeContext {
        let credential = Credential {
            id: CredentialId::new(),
            name: "Bot".into(),
            credential_type: credential_type.into(),
            fields: [("token".to_owned(), Secret::new(token))].into(),
        };
        let credential_id = credential.id.to_string();
        let mut params = params;
        params["credential"] = json!(credential_id);
        FakeContext::builder(spec(params))
            .descriptor(node.descriptor())
            .items(items)
            .credential(credential)
            .build()
    }

    fn node_at(base: &str) -> TelegramNode {
        TelegramNode::with_base_url(base)
    }

    async fn run(
        node: &TelegramNode,
        ctx: &FakeContext,
        items: Vec<Item>,
    ) -> Result<Vec<Item>, NodeError> {
        match node.execute(ctx, input(items)).await? {
            NodeOutcome::Output(mut ports) => Ok(ports.remove(MAIN_PORT).unwrap_or_default()),
            NodeOutcome::Suspend(_) => panic!("the Telegram step does not suspend"),
        }
    }

    fn base_params(chat: &str, text: &str) -> Value {
        json!({ "chat_id": chat, "text": text, "parse_mode": "none" })
    }

    fn ok_body(message_id: i64) -> (u16, Value) {
        (
            200,
            json!({ "ok": true, "result": { "message_id": message_id } }),
        )
    }

    async fn mount_scripted(server: &MockServer, responses: Vec<(u16, Value)>) {
        struct Scripted {
            queue: Arc<Mutex<VecDeque<(u16, Value)>>>,
        }
        impl wiremock::Respond for Scripted {
            fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
                let next = self
                    .queue
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| ok_body(99));
                ResponseTemplate::new(next.0).set_body_json(next.1)
            }
        }
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .respond_with(Scripted {
                queue: Arc::new(Mutex::new(VecDeque::from(responses))),
            })
            .mount(server)
            .await;
    }

    async fn sent_texts(server: &MockServer) -> Vec<String> {
        let mut texts = Vec::new();
        for request in server.received_requests().await.unwrap() {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            texts.push(body["text"].as_str().unwrap().to_owned());
        }
        texts
    }

    #[test]
    fn descriptor_documents_the_fields() {
        let descriptor = descriptor();
        assert_eq!(descriptor.node_type, "action.telegram");
        assert_eq!(descriptor.group, NodeGroup::Action);
        assert_eq!(descriptor.inputs, [MAIN_PORT]);
        assert!(!descriptor.safe_to_repeat);
        let keys: Vec<&str> = descriptor.params.iter().map(|field| field.key).collect();
        assert_eq!(
            keys,
            vec![
                "credential",
                "chat_id",
                "text",
                "parse_mode",
                "reply_to_message_id",
                "buttons"
            ]
        );
        assert_eq!(
            descriptor
                .params
                .iter()
                .find(|field| field.key == "parse_mode")
                .unwrap()
                .default,
            json!("none")
        );
    }

    #[test]
    fn validates_parameters() {
        let node = TelegramNode::new();
        assert!(
            node.validate(&json!({}))
                .iter()
                .any(|issue| issue.path == "chat_id")
        );
        assert!(
            node.validate(&json!({
                "chat_id": "bad",
                "text": " ",
                "parse_mode": "xml",
                "reply_to_message_id": "abc",
                "buttons": [
                    { "text": "", "url": "ftp://example.com" },
                    { "text": "Go" }
                ]
            }))
            .iter()
            .any(|issue| issue.path == "buttons[0].url")
        );
        assert!(
            node.validate(&json!({
                "chat_id": "bad",
                "text": " ",
                "parse_mode": "xml",
                "reply_to_message_id": "abc",
                "buttons": [
                    { "text": "", "url": "ftp://example.com" },
                    { "text": "Go" }
                ]
            }))
            .iter()
            .any(|issue| issue.path == "buttons[1].url")
        );
        let issues = node.validate(&json!({
            "chat_id": "-100123",
            "text": "Hello",
            "parse_mode": "html",
            "reply_to_message_id": "42",
            "buttons": [{ "text": "Open", "url": "https://example.com/a" }]
        }));
        assert!(issues.is_empty(), "{issues:?}");
        let issues = node.validate(&json!({
            "chat_id": "{{ $json.chat_id }}",
            "text": "{{ $json.text }}",
            "parse_mode": "markdown_v2",
            "reply_to_message_id": "{{ $json.message_id }}",
            "buttons": [{ "text": "{{ $json.label }}", "url": "{{ $json.url }}" }]
        }));
        assert!(issues.is_empty(), "{issues:?}");
        let long = "a".repeat(MAX_MESSAGE_UNITS + 1);
        assert!(
            node.validate(&json!({ "chat_id": "1", "text": long, "parse_mode": "html" }))
                .iter()
                .any(|issue| issue.path == "text")
        );
        assert!(
            node.validate(&json!({ "chat_id": "1", "text": long, "parse_mode": "none" }))
                .is_empty()
        );
    }

    #[test]
    fn splits_long_messages_safely() {
        assert_eq!(split_message("", 10), Vec::<String>::new());
        assert_eq!(split_message("hello", 10), vec!["hello"]);
        assert_eq!(split_message("hello world", 6), vec!["hello ", "world"]);
        assert_eq!(split_message("a\nb\nc", 3), vec!["a\n", "b\nc"]);
        let emoji = "😀😀😀";
        let chunks = split_message(emoji, 4);
        assert_eq!(chunks, vec!["😀😀", "😀"]);
        let long = "word ".repeat(2000);
        let chunks = split_message(&long, MAX_MESSAGE_UNITS);
        assert!(chunks.len() >= 3);
        assert!(
            chunks
                .iter()
                .all(|chunk| chunk.encode_utf16().count() <= MAX_MESSAGE_UNITS)
        );
        assert_eq!(chunks.concat(), long);
        let no_break = "x".repeat(MAX_MESSAGE_UNITS + 10);
        let chunks = split_message(&no_break, MAX_MESSAGE_UNITS);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks.concat(), no_break);
        assert!(
            chunks
                .iter()
                .all(|chunk| chunk.encode_utf16().count() <= MAX_MESSAGE_UNITS)
        );
        assert!(split_message("   ", 10).is_empty());
        let trailing = format!("{}\n\n", "a".repeat(MAX_MESSAGE_UNITS));
        let chunks = split_message(&trailing, MAX_MESSAGE_UNITS);
        assert_eq!(chunks.len(), 1);
        assert!(chunks.iter().all(|chunk| !chunk.trim().is_empty()));
    }

    #[tokio::test]
    async fn sends_text_with_formatting_reply_and_buttons() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "result": { "message_id": 77, "chat": { "id": -100123 } }
            })))
            .mount(&server)
            .await;
        let node = node_at(&server.uri());
        let params = json!({
            "chat_id": "-100123",
            "text": "Hello <b>world</b>",
            "parse_mode": "html",
            "reply_to_message_id": "42",
            "buttons": [
                { "text": "Docs", "url": "https://example.com/docs" },
                { "text": "Help", "url": "https://example.com/help" }
            ]
        });
        let ctx = context(&node, params, vec![item(json!({}))], "telegram", TOKEN);
        let output = run(&node, &ctx, vec![item(json!({}))]).await.unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].json["ok"], true);
        assert_eq!(output[0].json["chat_id"], -100123);
        assert_eq!(output[0].json["message_id"], 77);
        assert_eq!(output[0].json["message_ids"], json!([77]));

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url.path(), format!("/bot{TOKEN}/sendMessage"));
        let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["chat_id"], -100123);
        assert_eq!(body["text"], "Hello <b>world</b>");
        assert_eq!(body["parse_mode"], "HTML");
        assert_eq!(body["reply_to_message_id"], 42);
        assert_eq!(
            body["reply_markup"]["inline_keyboard"],
            json!([
                [{ "text": "Docs", "url": "https://example.com/docs" }],
                [{ "text": "Help", "url": "https://example.com/help" }]
            ])
        );
    }

    #[tokio::test]
    async fn sends_plain_text_without_optional_fields() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "result": { "message_id": 1 }
            })))
            .mount(&server)
            .await;
        let node = node_at(&server.uri());
        let params = json!({ "chat_id": "@mychannel", "text": "Hi", "parse_mode": "none" });
        let ctx = context(&node, params, vec![item(json!({}))], "telegram", TOKEN);
        run(&node, &ctx, vec![item(json!({}))]).await.unwrap();
        let requests = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["chat_id"], "@mychannel");
        assert_eq!(body["text"], "Hi");
        assert!(body.get("parse_mode").is_none());
        assert!(body.get("reply_to_message_id").is_none());
        assert!(body.get("reply_markup").is_none());
    }

    #[tokio::test]
    async fn splits_long_text_and_puts_reply_and_buttons_on_the_ends() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "result": { "message_id": 5 }
            })))
            .mount(&server)
            .await;
        let node = node_at(&server.uri());
        let long = "word ".repeat(2000);
        let params = json!({
            "chat_id": 123,
            "text": long,
            "parse_mode": "none",
            "reply_to_message_id": 9,
            "buttons": [{ "text": "Open", "url": "https://example.com" }]
        });
        let ctx = context(&node, params, vec![item(json!({}))], "telegram", TOKEN);
        let output = run(&node, &ctx, vec![item(json!({}))]).await.unwrap();
        assert_eq!(output[0].json["message_ids"].as_array().unwrap().len(), 3);

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 3);
        let mut bodies = Vec::new();
        for request in &requests {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            assert!(body.get("parse_mode").is_none());
            let text = body["text"].as_str().unwrap();
            assert!(text.encode_utf16().count() <= MAX_MESSAGE_UNITS);
            bodies.push(body);
        }
        assert_eq!(bodies[0]["reply_to_message_id"], 9);
        assert!(bodies[1].get("reply_to_message_id").is_none());
        assert!(bodies[0].get("reply_markup").is_none());
        assert!(bodies[1].get("reply_markup").is_none());
        assert_eq!(
            bodies[2]["reply_markup"]["inline_keyboard"],
            json!([[{ "text": "Open", "url": "https://example.com" }]])
        );
        let joined: String = bodies
            .iter()
            .map(|body| body["text"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(joined, long);
    }

    #[tokio::test]
    async fn maps_rate_limits_and_rejections_without_the_token() {
        let mapped = api_error(
            429,
            Some(&json!({
                "ok": false,
                "error_code": 429,
                "description": "Too Many Requests: retry after 7",
                "parameters": { "retry_after": 7 }
            })),
            TOKEN,
        );
        assert_eq!(mapped.code, "telegram_rate_limited");
        assert!(mapped.retryable);
        assert_eq!(mapped.retry_after, Some(Duration::from_secs(7)));
        assert!(!format!("{mapped:?}").contains(TOKEN));

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .respond_with(ResponseTemplate::new(429).set_body_json(json!({
                "ok": false,
                "error_code": 429,
                "description": "Too Many Requests",
                "parameters": { "retry_after": 0 }
            })))
            .mount(&server)
            .await;
        let node = node_at(&server.uri());
        let ctx = context(
            &node,
            base_params("123", "Hi"),
            vec![item(json!({}))],
            "telegram",
            TOKEN,
        );
        let error = run(&node, &ctx, vec![item(json!({}))]).await.unwrap_err();
        assert_eq!(error.code, "telegram_rate_limited");
        assert!(error.retryable);
        assert_eq!(error.retry_after, Some(Duration::ZERO));
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            1 + MAX_RATE_LIMIT_RETRIES as usize
        );
        assert!(!format!("{error:?}").contains(TOKEN));

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "ok": false,
                "error_code": 401,
                "description": format!("Unauthorized {TOKEN}")
            })))
            .mount(&server)
            .await;
        let node = node_at(&server.uri());
        let ctx = context(
            &node,
            base_params("123", "Hi"),
            vec![item(json!({}))],
            "telegram",
            TOKEN,
        );
        let error = run(&node, &ctx, vec![item(json!({}))]).await.unwrap_err();
        assert_eq!(error.code, "telegram_unauthorized");
        assert!(!error.retryable);
        assert!(!format!("{error:?}").contains(TOKEN));

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "ok": false,
                "error_code": 400,
                "description": "Bad Request: chat not found"
            })))
            .mount(&server)
            .await;
        let node = node_at(&server.uri());
        let ctx = context(
            &node,
            base_params("123", "Hi"),
            vec![item(json!({}))],
            "telegram",
            TOKEN,
        );
        let error = run(&node, &ctx, vec![item(json!({}))]).await.unwrap_err();
        assert_eq!(error.code, "telegram_rejected");
        assert!(error.message.contains("chat not found"));
        assert!(!error.retryable);

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let node = node_at(&server.uri());
        let ctx = context(
            &node,
            base_params("123", "Hi"),
            vec![item(json!({}))],
            "telegram",
            TOKEN,
        );
        let error = run(&node, &ctx, vec![item(json!({}))]).await.unwrap_err();
        assert_eq!(error.code, "telegram_unavailable");
        assert!(error.retryable);
        assert!(!format!("{error:?}").contains(TOKEN));
    }

    #[tokio::test]
    async fn unreachable_errors_are_retryable_and_safe() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let node = node_at(&format!("http://127.0.0.1:{port}"));
        let ctx = context(
            &node,
            base_params("123", "Hi"),
            vec![item(json!({}))],
            "telegram",
            TOKEN,
        );
        let error = run(&node, &ctx, vec![item(json!({}))]).await.unwrap_err();
        assert_eq!(error.code, "telegram_unreachable");
        assert!(error.retryable);
        let text = format!("{error:?}");
        assert!(!text.contains(TOKEN), "{text}");
        assert!(!text.contains("sendMessage"), "{text}");
    }

    #[tokio::test]
    async fn partial_long_message_failure_is_not_retried_automatically() {
        let server = MockServer::start().await;
        mount_scripted(
            &server,
            vec![
                ok_body(1),
                (
                    400,
                    json!({
                        "ok": false,
                        "error_code": 400,
                        "description": "Bad Request: message is too long"
                    }),
                ),
            ],
        )
        .await;
        let node = node_at(&server.uri());
        let long = "word ".repeat(2000);
        let ctx = context(
            &node,
            base_params("123", &long),
            vec![item(json!({}))],
            "telegram",
            TOKEN,
        );
        let error = run(&node, &ctx, vec![item(json!({}))]).await.unwrap_err();
        assert_eq!(error.code, "telegram_rejected");
        assert!(!error.retryable);
        assert!(error.message.contains("1 message(s) were already sent"));
        assert_eq!(error.details.unwrap()["sent_message_ids"], json!([1]));
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn retries_only_the_rate_limited_chunk() {
        let server = MockServer::start().await;
        mount_scripted(
            &server,
            vec![
                ok_body(11),
                (
                    429,
                    json!({
                        "ok": false,
                        "error_code": 429,
                        "description": "Too Many Requests",
                        "parameters": { "retry_after": 0 }
                    }),
                ),
                ok_body(12),
                ok_body(13),
            ],
        )
        .await;
        let node = node_at(&server.uri());
        let long = "word ".repeat(2000);
        let ctx = context(
            &node,
            base_params("123", &long),
            vec![item(json!({}))],
            "telegram",
            TOKEN,
        );
        let output = run(&node, &ctx, vec![item(json!({}))]).await.unwrap();
        assert_eq!(output[0].json["message_ids"], json!([11, 12, 13]));
        let texts = sent_texts(&server).await;
        assert_eq!(texts.len(), 4);
        assert_eq!(texts[1], texts[2], "only the rate-limited chunk is resent");
        let joined = format!("{}{}{}", texts[0], texts[1], texts[3]);
        assert_eq!(joined, long);
        assert!(texts.iter().all(|text| !text.trim().is_empty()));
    }

    #[tokio::test]
    async fn rate_limit_on_a_later_item_does_not_resend_earlier_items() {
        let server = MockServer::start().await;
        mount_scripted(
            &server,
            vec![
                ok_body(1),
                (
                    429,
                    json!({
                        "ok": false,
                        "error_code": 429,
                        "description": "Too Many Requests",
                        "parameters": { "retry_after": 0 }
                    }),
                ),
                ok_body(2),
            ],
        )
        .await;
        let node = node_at(&server.uri());
        let params = json!({
            "chat_id": "123",
            "text": "{{ $json.text }}",
            "parse_mode": "none"
        });
        let items = vec![item(json!({ "text": "A" })), item(json!({ "text": "B" }))];
        let ctx = context(&node, params, items.clone(), "telegram", TOKEN);
        let output = run(&node, &ctx, items).await.unwrap();
        assert_eq!(output.len(), 2);
        assert_eq!(output[0].json["message_ids"], json!([1]));
        assert_eq!(output[1].json["message_ids"], json!([2]));
        assert_eq!(sent_texts(&server).await, vec!["A", "B", "B"]);
    }

    #[tokio::test]
    async fn errors_after_a_sent_message_are_not_retryable_and_report_sent_ids() {
        let server = MockServer::start().await;
        let mut responses = vec![ok_body(1)];
        for _ in 0..10 {
            responses.push((
                429,
                json!({
                    "ok": false,
                    "error_code": 429,
                    "description": "Too Many Requests",
                    "parameters": { "retry_after": 0 }
                }),
            ));
        }
        mount_scripted(&server, responses).await;
        let node = node_at(&server.uri());
        let params = json!({
            "chat_id": "123",
            "text": "{{ $json.text }}",
            "parse_mode": "none"
        });
        let items = vec![item(json!({ "text": "A" })), item(json!({ "text": "B" }))];
        let ctx = context(&node, params, items.clone(), "telegram", TOKEN);
        let error = run(&node, &ctx, items).await.unwrap_err();
        assert_eq!(error.code, "telegram_rate_limited");
        assert!(!error.retryable);
        assert!(error.message.contains("1 message(s) were already sent"));
        assert_eq!(error.details.unwrap()["sent_message_ids"], json!([1]));
        let texts = sent_texts(&server).await;
        assert_eq!(texts.len(), 1 + 1 + MAX_RATE_LIMIT_RETRIES as usize);
        assert_eq!(texts[0], "A");
        assert!(texts[1..].iter().all(|text| text == "B"));
    }

    #[tokio::test]
    async fn rejects_over_long_formatted_text_before_sending() {
        let server = MockServer::start().await;
        let node = node_at(&server.uri());
        let body = "a".repeat(MAX_MESSAGE_UNITS);
        let cases = [
            ("html", format!("<b>{body}</b>")),
            ("markdown", format!("*{body}*")),
            ("markdown_v2", format!("*{body}*")),
        ];
        for (mode, text) in cases {
            let params = json!({ "chat_id": "123", "text": text, "parse_mode": mode });
            let ctx = context(&node, params, vec![item(json!({}))], "telegram", TOKEN);
            let error = run(&node, &ctx, vec![item(json!({}))]).await.unwrap_err();
            assert_eq!(error.code, "telegram_message_too_long", "{mode}");
            assert!(!error.retryable, "{mode}");
        }
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn retry_wait_is_bounded() {
        assert_eq!(retry_wait(Some(Duration::from_secs(9999))), MAX_RETRY_WAIT);
        assert_eq!(
            retry_wait(Some(Duration::from_secs(2))),
            Duration::from_secs(2)
        );
        assert_eq!(retry_wait(None), DEFAULT_RETRY_WAIT);
    }

    #[tokio::test]
    async fn retry_wait_stops_when_cancelled() {
        let cancel = CancellationToken::new();
        assert!(wait_for_retry(Duration::ZERO, &cancel).await);
        cancel.cancel();
        assert!(!wait_for_retry(Duration::from_secs(60), &cancel).await);
    }

    #[tokio::test]
    async fn requires_a_telegram_credential_and_handles_empty_input() {
        let server = MockServer::start().await;
        let node = node_at(&server.uri());
        let ctx = context(
            &node,
            base_params("123", "Hi"),
            vec![item(json!({}))],
            "bearer",
            TOKEN,
        );
        let error = run(&node, &ctx, vec![item(json!({}))]).await.unwrap_err();
        assert_eq!(error.code, "invalid_credential");
        assert!(!format!("{error:?}").contains(TOKEN));

        let ctx = context(
            &node,
            json!({ "credential": "unused", "chat_id": "123", "text": "Hi" }),
            vec![],
            "telegram",
            TOKEN,
        );
        let output = run(&node, &ctx, vec![]).await.unwrap();
        assert!(output.is_empty());
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn sends_one_message_per_input_item_with_expressions() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "result": { "message_id": 3 }
            })))
            .mount(&server)
            .await;
        let node = node_at(&server.uri());
        let params = json!({
            "chat_id": "{{ $json.chat_id }}",
            "text": "Hi {{ $json.name }}",
            "parse_mode": "none"
        });
        let items = vec![
            item(json!({ "chat_id": 1, "name": "Ana" })),
            item(json!({ "chat_id": 2, "name": "Luis" })),
        ];
        let ctx = context(&node, params, items.clone(), "telegram", TOKEN);
        let output = run(&node, &ctx, items).await.unwrap();
        assert_eq!(output.len(), 2);
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        let first: Value = serde_json::from_slice(&requests[0].body).unwrap();
        let second: Value = serde_json::from_slice(&requests[1].body).unwrap();
        assert_eq!(first["chat_id"], 1);
        assert_eq!(first["text"], "Hi Ana");
        assert_eq!(second["chat_id"], 2);
        assert_eq!(second["text"], "Hi Luis");
    }

    #[tokio::test]
    async fn registered_in_the_node_registry() {
        let mut registry = NodeRegistry::new();
        register(&mut registry);
        let node = registry.get("action.telegram", 1).expect("registered");
        assert_eq!(node.descriptor().group, NodeGroup::Action);
        assert_eq!(node.outputs(&json!({})), vec![MAIN_PORT]);
        let _ = Arc::new(node);
    }
}
