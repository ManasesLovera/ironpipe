//! A small Telegram Bot API client for long polling.
//!
//! Request addresses contain the bot token, so no address is ever included in an
//! error, a log line, or the `Debug` output of a type in this module.

use std::fmt;
use std::time::Duration;

use ironpipe_core::Secret;
use reqwest::{StatusCode, Url};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// Default Telegram Bot API address.
pub const DEFAULT_API_BASE: &str = "https://api.telegram.org";

/// Large responses are rejected instead of being read forever.
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Longest diagnostic text kept in an error.
const MAX_DIAGNOSTIC_CHARS: usize = 300;

/// Telegram's Bot API address, or the `IRONPIPE_TELEGRAM_API_BASE` environment
/// variable when it is set. The override exists for self-hosted Bot API servers and
/// local mock servers in tests.
#[must_use]
pub fn default_api_base() -> String {
    match std::env::var("IRONPIPE_TELEGRAM_API_BASE") {
        Ok(value) if !value.trim().is_empty() => value.trim().to_owned(),
        _ => DEFAULT_API_BASE.to_owned(),
    }
}

/// Why a Telegram Bot API call failed.
///
/// Messages never include the bot token, a request address, or response text that
/// could contain them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TelegramError {
    /// The configured address or token cannot be used.
    #[error("{0}")]
    InvalidConfig(String),
    /// Telegram rejected the bot token.
    #[error("Telegram rejected the bot token. Check the bot token in the credential.")]
    Unauthorized,
    /// The bot has a webhook set, so long polling cannot be used.
    #[error(
        "Telegram says this bot already has a webhook set. Remove the webhook in Telegram \
         (or call deleteWebhook) before using long polling."
    )]
    WebhookActive,
    /// Another program is polling this bot.
    #[error(
        "Telegram says another program is already polling this bot. Stop the other poller \
         (for example, another ironpipe instance) and try again."
    )]
    OtherPoller,
    /// Another conflict reported by Telegram.
    #[error("Telegram refused the request because of a conflict: {0}")]
    Conflict(String),
    /// Telegram asked to wait before the next request.
    #[error("Telegram is rate limiting this bot. Wait before trying again.")]
    RateLimited {
        /// How long Telegram asked to wait, if it said.
        retry_after: Option<Duration>,
    },
    /// Telegram returned a server error.
    #[error("Telegram returned HTTP {status}. Try again later.")]
    Unavailable {
        /// HTTP status.
        status: u16,
    },
    /// Telegram rejected the request.
    #[error("Telegram returned HTTP {status}: {description}")]
    Api {
        /// HTTP status.
        status: u16,
        /// Telegram's description, without the token.
        description: String,
    },
    /// Telegram sent something that is not a Bot API answer.
    #[error("Telegram sent an unexpected response.")]
    InvalidResponse,
    /// Telegram's answer was larger than the client reads.
    #[error("Telegram sent a response that is too large.")]
    ResponseTooLarge,
    /// Telegram could not be reached.
    #[error("Could not reach Telegram: {0}")]
    Unreachable(String),
    /// The task was cancelled while the request was in flight.
    #[error("The Telegram request was cancelled.")]
    Cancelled,
}

impl TelegramError {
    /// How long the caller should wait when Telegram asked for a specific delay.
    #[must_use]
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::RateLimited { retry_after } => *retry_after,
            _ => None,
        }
    }

    /// Whether the caller stopped the request.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

/// A Bot API client bound to one bot token.
pub struct BotApi {
    base_url: Url,
    bot_id: String,
    token: Secret,
    http: reqwest::Client,
}

impl fmt::Debug for BotApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BotApi")
            .field("base_url", &self.base_url.as_str())
            .field("bot_id", &self.bot_id)
            .field("token", &self.token)
            .finish_non_exhaustive()
    }
}

impl BotApi {
    /// Creates a client for a Bot API base address and bot token.
    ///
    /// # Errors
    ///
    /// Returns [`TelegramError::InvalidConfig`] if the address is not an HTTP or HTTPS
    /// address without credentials, if the token is empty, or if the token contains
    /// characters that cannot be part of a request path.
    pub fn new(
        base_url: &str,
        token: Secret,
        http: reqwest::Client,
    ) -> Result<Self, TelegramError> {
        let base_url = parse_base_url(base_url)?;
        let bot_id = validate_token(&token)?;
        Ok(Self {
            base_url,
            bot_id,
            token,
            http,
        })
    }

    /// The numeric bot ID from the token. It is public and survives token rotation.
    #[must_use]
    pub fn bot_id(&self) -> &str {
        &self.bot_id
    }

    /// Replaces any appearance of the token in `message` with `[redacted]`.
    #[must_use]
    pub fn redact(&self, message: &str) -> String {
        redact_token(message, &self.token)
    }

    /// Fetches updates with long polling.
    ///
    /// `offset` is the first update ID to return. No update with a smaller ID is
    /// returned, and an update confirms every earlier one.
    ///
    /// # Errors
    ///
    /// Returns a [`TelegramError`] when the request fails or Telegram reports one.
    pub async fn get_updates(
        &self,
        offset: Option<i64>,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<Vec<Value>, TelegramError> {
        let mut body = serde_json::Map::new();
        if let Some(offset) = offset {
            body.insert("offset".into(), json!(offset));
        }
        let seconds = timeout.as_secs().min(50);
        body.insert("timeout".into(), json!(seconds));
        body.insert("allowed_updates".into(), json!(["message"]));

        let answer = self
            .post("getUpdates", Value::Object(body), timeout, cancel)
            .await?;
        let result = answer.get("result").ok_or(TelegramError::InvalidResponse)?;
        let updates = result.as_array().ok_or(TelegramError::InvalidResponse)?;
        if updates.iter().any(|update| !update.is_object()) {
            return Err(TelegramError::InvalidResponse);
        }
        Ok(updates.clone())
    }

    /// Sends one Bot API request and checks the common `ok` envelope.
    async fn post(
        &self,
        method: &str,
        body: Value,
        long_poll: Duration,
        cancel: &CancellationToken,
    ) -> Result<Value, TelegramError> {
        let url = self.endpoint(method)?;
        let request_timeout = long_poll
            .checked_add(Duration::from_secs(15))
            .unwrap_or(Duration::from_secs(65));
        let http = self.http.clone();
        let token = self.token.clone();
        let work = async move {
            let mut response = http
                .post(url)
                .timeout(request_timeout)
                .json(&body)
                .send()
                .await
                .map_err(|error| transport_error(error, &token))?;
            let status = response.status();
            let mut bytes = Vec::new();
            if let Some(length) = response.content_length()
                && length > MAX_RESPONSE_BYTES as u64
            {
                return Err(TelegramError::ResponseTooLarge);
            }
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|error| transport_error(error, &token))?
            {
                if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                    return Err(TelegramError::ResponseTooLarge);
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok::<_, TelegramError>((status, bytes))
        };
        let (status, bytes) = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(TelegramError::Cancelled),
            result = work => result?,
        };
        interpret_answer(status, &bytes, &self.token)
    }

    fn endpoint(&self, method: &str) -> Result<Url, TelegramError> {
        let mut url = self.base_url.clone();
        {
            let mut segments = url.path_segments_mut().map_err(|()| {
                TelegramError::InvalidConfig("The Telegram API address is not valid.".into())
            })?;
            segments.pop_if_empty();
            segments.push(&format!("bot{}", self.token.expose()));
            segments.push(method);
        }
        Ok(url)
    }
}

fn parse_base_url(raw: &str) -> Result<Url, TelegramError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(TelegramError::InvalidConfig(
            "The Telegram API address must not be empty.".into(),
        ));
    }
    let url = Url::parse(trimmed).map_err(|_| {
        TelegramError::InvalidConfig("The Telegram API address is not valid.".into())
    })?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(TelegramError::InvalidConfig(
            "The Telegram API address must start with http:// or https://.".into(),
        ));
    }
    if url.host().is_none() {
        return Err(TelegramError::InvalidConfig(
            "The Telegram API address needs a host name or address.".into(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(TelegramError::InvalidConfig(
            "Remove the user name and password from the Telegram API address.".into(),
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(TelegramError::InvalidConfig(
            "The Telegram API address must not include a query or fragment.".into(),
        ));
    }
    Ok(url)
}

/// The numeric bot ID from a bot token, when the token has Telegram's
/// `<numeric bot ID>:<secret>` shape.
#[must_use]
pub fn bot_id_from_token(token: &Secret) -> Option<String> {
    validate_token(token).ok()
}

fn validate_token(token: &Secret) -> Result<String, TelegramError> {
    let raw = token.expose();
    if raw.is_empty() {
        return Err(TelegramError::InvalidConfig("Enter the bot token.".into()));
    }
    let Some((bot_id, secret)) = raw.split_once(':') else {
        return Err(TelegramError::InvalidConfig(
            "The bot token is not valid. Copy the whole token from BotFather.".into(),
        ));
    };
    let numeric_id = !bot_id.is_empty() && bot_id.bytes().all(|byte| byte.is_ascii_digit());
    let secret_ok = !secret.is_empty()
        && secret
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if !numeric_id || !secret_ok {
        return Err(TelegramError::InvalidConfig(
            "The bot token is not valid. Copy the whole token from BotFather.".into(),
        ));
    }
    Ok(bot_id.to_owned())
}

fn redact_token(message: &str, token: &Secret) -> String {
    let raw = token.expose();
    if raw.is_empty() {
        return truncate(message, MAX_DIAGNOSTIC_CHARS);
    }
    let mut redacted = message.replace(&format!("bot{raw}"), "[redacted]");
    redacted = redacted.replace(raw, "[redacted]");
    truncate(&redacted, MAX_DIAGNOSTIC_CHARS)
}

fn truncate(message: &str, max_chars: usize) -> String {
    let trimmed = message.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn transport_error(error: reqwest::Error, token: &Secret) -> TelegramError {
    let detail = redact_token(&error.without_url().to_string(), token);
    let detail = detail.trim();
    if detail.is_empty() {
        TelegramError::Unreachable("Telegram did not answer.".into())
    } else {
        TelegramError::Unreachable(detail.to_owned())
    }
}

/// Turns a Bot API answer into a result or a mapped error.
fn interpret_answer(
    status: StatusCode,
    bytes: &[u8],
    token: &Secret,
) -> Result<Value, TelegramError> {
    let parsed: Option<Value> = serde_json::from_slice(bytes).ok();
    let ok = parsed
        .as_ref()
        .and_then(|value| value.get("ok"))
        .and_then(Value::as_bool);
    let code = parsed
        .as_ref()
        .and_then(|value| value.get("error_code"))
        .and_then(Value::as_u64)
        .and_then(|code| u16::try_from(code).ok())
        .unwrap_or_else(|| status.as_u16());
    if status.is_success() && ok == Some(true) {
        return parsed.ok_or(TelegramError::InvalidResponse);
    }
    let description = parsed
        .as_ref()
        .and_then(|value| value.get("description"))
        .and_then(Value::as_str)
        .map(|text| redact_token(text, token))
        .unwrap_or_default();
    let retry_after = parsed
        .as_ref()
        .and_then(|value| value.pointer("/parameters/retry_after"))
        .and_then(Value::as_u64)
        .map(Duration::from_secs)
        .or_else(|| parse_retry_after(&description));
    Err(classify(status.as_u16(), code, &description, retry_after))
}

fn classify(
    http_status: u16,
    code: u16,
    description: &str,
    retry_after: Option<Duration>,
) -> TelegramError {
    match code {
        401 | 404 => TelegramError::Unauthorized,
        429 => TelegramError::RateLimited { retry_after },
        409 => {
            let lower = description.to_ascii_lowercase();
            if lower.contains("webhook") {
                TelegramError::WebhookActive
            } else if lower.contains("terminated by other getupdates")
                || lower.contains("only one bot instance")
                || lower.contains("another getupdates")
            {
                TelegramError::OtherPoller
            } else if description.is_empty() {
                TelegramError::Conflict("Telegram did not give a description.".into())
            } else {
                TelegramError::Conflict(description.to_owned())
            }
        }
        500..=599 => TelegramError::Unavailable {
            status: if http_status >= 500 {
                http_status
            } else {
                code
            },
        },
        _ => TelegramError::Api {
            status: if http_status >= 400 {
                http_status
            } else {
                code
            },
            description: if description.is_empty() {
                "Telegram did not give a description.".into()
            } else {
                description.to_owned()
            },
        },
    }
}

fn parse_retry_after(description: &str) -> Option<Duration> {
    let lower = description.to_ascii_lowercase();
    let index = lower.find("retry after")?;
    let rest = lower[index + "retry after".len()..].trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let seconds: u64 = digits.parse().ok()?;
    Some(Duration::from_secs(seconds))
}
