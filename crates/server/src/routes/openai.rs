//! The OpenAI-compatible routes of agents, authenticated by API token only.

use std::{collections::VecDeque, convert::Infallible};

use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Path, Request, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{AUTHORIZATION, RETRY_AFTER},
    },
    response::{IntoResponse, Response, sse::Event},
    routing::{get, post},
};
use futures_util::{StreamExt, stream};
use ironpipe_ai::agent::{
    HistoryMessage, HistoryRole, TurnError, TurnErrorKind, TurnEvent, TurnOutcome, TurnRequest,
};
use ironpipe_core::{Agent, AgentChannelKind, CancellationToken, TokenId, store::StoreError};
use serde::Deserialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use super::agents::event_stream;
use crate::{
    agents::{Turn, TurnItem},
    auth::token_hash,
    pages::limit,
    state::AppState,
};

const MAX_BODY_BYTES: usize = 1024 * 1024;
const REQUESTS_PER_MINUTE: usize = 60;
const MAX_USER_CHARS: usize = 256;
/// How often a token's last use is written.
const TOUCH_INTERVAL_SECS: i64 = 60;
const CHANNEL: &str = "api";

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/{slug}/models", get(models))
        .route("/v1/{slug}/chat/completions", post(completions))
}

/// An error in the shape OpenAI clients read.
struct OpenAiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    retry_after: Option<u64>,
}

impl OpenAiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retry_after: None,
        }
    }

    fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request", message)
    }

    fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "invalid_api_key",
            "Send a valid ironpipe API token as Authorization: Bearer <token>.",
        )
    }

    fn body(&self) -> Value {
        let kind = match self.status {
            StatusCode::UNAUTHORIZED => "authentication_error",
            StatusCode::TOO_MANY_REQUESTS => "rate_limit_error",
            status if status.is_server_error() => "server_error",
            _ => "invalid_request_error",
        };
        json!({ "error": { "message": self.message, "type": kind, "code": self.code } })
    }
}

impl IntoResponse for OpenAiError {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(self.body())).into_response();
        if let Some(seconds) = self.retry_after {
            response
                .headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

impl From<StoreError> for OpenAiError {
    fn from(error: StoreError) -> Self {
        tracing::error!(%error, "OpenAI-compatible request could not read storage");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "The server could not complete the request.",
        )
    }
}

impl From<TurnError> for OpenAiError {
    fn from(error: TurnError) -> Self {
        let (status, code) = match error.kind {
            TurnErrorKind::NoModel => (StatusCode::UNPROCESSABLE_ENTITY, "model_not_configured"),
            TurnErrorKind::Model | TurnErrorKind::Interrupted => {
                (StatusCode::BAD_GATEWAY, "model_error")
            }
            TurnErrorKind::TooManyToolRounds => (StatusCode::BAD_GATEWAY, "too_many_tool_rounds"),
            TurnErrorKind::Cancelled => (StatusCode::SERVICE_UNAVAILABLE, "cancelled"),
            TurnErrorKind::Storage => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
        };
        Self::new(status, code, error.message)
    }
}

/// Accepts only a bearer API token; session cookies are ignored.
async fn authorize(state: &AppState, headers: &HeaderMap) -> Result<TokenId, OpenAiError> {
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim())
        .filter(|token| !token.is_empty())
        .ok_or_else(OpenAiError::unauthorized)?;
    let hash = token_hash(token);
    let row = state
        .store()
        .find_token(&hash)
        .await?
        .filter(|row| bool::from(row.token_hash.0.ct_eq(&hash.0)))
        .ok_or_else(OpenAiError::unauthorized)?;
    let now = state.clock().now();
    if row
        .last_used_at
        .is_none_or(|at| now - at >= chrono::Duration::seconds(TOUCH_INTERVAL_SECS))
    {
        state.store().touch_token(row.id, now).await?;
    }
    Ok(row.id)
}

/// Authenticates, limits, and finds an agent with an enabled `api` channel.
async fn admit(state: &AppState, headers: &HeaderMap, slug: &str) -> Result<Agent, OpenAiError> {
    let token = authorize(state, headers).await?;
    limit::check(
        &format!("openai:{token}"),
        REQUESTS_PER_MINUTE,
        60,
        state.clock().now(),
    )
    .map_err(|seconds| OpenAiError {
        retry_after: Some(seconds),
        ..OpenAiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_exceeded",
            format!("Too many requests. Try again in {seconds} seconds."),
        )
    })?;
    state
        .store()
        .find_agent_by_slug(slug)
        .await?
        .filter(|agent| {
            agent
                .channels
                .iter()
                .any(|c| c.kind == AgentChannelKind::Api && c.enabled)
        })
        .ok_or_else(|| {
            OpenAiError::new(
                StatusCode::NOT_FOUND,
                "model_not_found",
                "No agent with this address accepts API requests.",
            )
        })
}

async fn models(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, OpenAiError> {
    let agent = admit(&state, &headers, &slug).await?;
    Ok(Json(json!({
        "object": "list",
        "data": [{
            "id": format!("agent-{}", agent.slug),
            "object": "model",
            "created": agent.created_at.timestamp(),
            "owned_by": "ironpipe",
        }],
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    /// Accepted for compatibility; the agent chooses its model.
    #[serde(default, rename = "model")]
    _model: Option<String>,
    messages: Vec<Message>,
    #[serde(default)]
    stream: Option<bool>,
    #[serde(default)]
    user: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    role: Role,
    content: String,
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Role {
    System,
    User,
    Assistant,
}

/// The parts of a turn found in the messages of a request.
#[derive(Debug)]
struct Conversation {
    input: String,
    history: Option<Vec<HistoryMessage>>,
    system: Option<String>,
}

fn conversation(messages: Vec<Message>) -> Option<Conversation> {
    let last_user = messages.iter().rposition(|m| m.role == Role::User)?;
    let mut system = Vec::new();
    let mut history = Vec::new();
    let mut input = String::new();
    for (position, message) in messages.into_iter().enumerate() {
        let role = match message.role {
            Role::System => {
                system.push(message.content);
                continue;
            }
            Role::User => HistoryRole::User,
            Role::Assistant => HistoryRole::Assistant,
        };
        if position == last_user {
            input = message.content;
        } else if position < last_user {
            history.push(HistoryMessage {
                role,
                content: message.content,
            });
        }
    }
    Some(Conversation {
        input,
        // With nothing earlier, the stored session memory applies.
        history: (!history.is_empty()).then_some(history),
        system: (!system.is_empty()).then(|| system.join("\n\n")),
    })
}

async fn completions(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    request: Request,
) -> Result<Response, OpenAiError> {
    let (parts, body) = request.into_parts();
    let agent = admit(&state, &parts.headers, &slug).await?;
    let bytes = to_bytes(body, MAX_BODY_BYTES).await.map_err(|_| {
        OpenAiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "body_too_large",
            "The request body is over 1 MiB or could not be read.",
        )
    })?;
    let body: Body = serde_json::from_slice(&bytes).map_err(|error| {
        // The parser's text can quote the request, so only the position is given.
        OpenAiError::bad_request(format!(
            "The body must be JSON with only model, messages, stream, and user, and each \
             message only a role (system, user, or assistant) and text content. Check line \
             {}, column {}.",
            error.line(),
            error.column()
        ))
    })?;
    let user = body.user.filter(|user| !user.is_empty());
    if user
        .as_ref()
        .is_some_and(|u| u.chars().count() > MAX_USER_CHARS)
    {
        return Err(OpenAiError::bad_request(
            "Use at most 256 characters for user.",
        ));
    }
    let conversation = conversation(body.messages)
        .filter(|c| !c.input.trim().is_empty())
        .ok_or_else(|| {
            OpenAiError::bad_request("Send at least one user message with text content.")
        })?;
    if agent.model.primary.is_none() {
        return Err(OpenAiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "model_not_configured",
            "This agent has no model yet. Choose a primary model in its settings.",
        ));
    }
    let slug = agent.slug.clone();
    let request = TurnRequest {
        session_key: format!("api:{}", user.as_deref().unwrap_or("default")),
        external_user: user,
        agent,
        channel: CHANNEL.into(),
        input: conversation.input,
        history: conversation.history,
        extra_instructions: conversation.system,
        // Replaced by the turn.
        cancel: CancellationToken::new(),
    };
    let turn = Turn::start(
        state.agents().runtime().clone(),
        request,
        &state.shutdown_signal(),
    );
    let reply = Reply {
        id: format!("chatcmpl-{}", Uuid::now_v7().simple()),
        created: state.clock().now().timestamp(),
        model: format!("agent-{slug}"),
    };
    if body.stream.unwrap_or(false) {
        stream_reply(turn, reply).await
    } else {
        full_reply(turn, reply).await
    }
}

/// What every part of one answer shares.
struct Reply {
    id: String,
    created: i64,
    /// The agent's model name, used until the answering model is known.
    model: String,
}

fn usage(outcome: &TurnOutcome) -> Value {
    let (input, output) = (outcome.usage.tokens_in, outcome.usage.tokens_out);
    json!({
        "prompt_tokens": input,
        "completion_tokens": output,
        "total_tokens": input.saturating_add(output),
    })
}

fn stopped() -> OpenAiError {
    OpenAiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal_error",
        "The server could not complete the request.",
    )
}

async fn full_reply(mut turn: Turn, reply: Reply) -> Result<Response, OpenAiError> {
    while let Some(item) = turn.next().await {
        let TurnItem::End(result) = item else {
            continue;
        };
        let outcome = (*result)?;
        return Ok(Json(json!({
            "id": reply.id,
            "object": "chat.completion",
            "created": reply.created,
            "model": outcome.model.as_deref().unwrap_or(&reply.model),
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": outcome.text },
                "finish_reason": "stop",
            }],
            "usage": usage(&outcome),
        }))
        .into_response());
    }
    Err(stopped())
}

impl Reply {
    fn chunk(&self, model: &str, delta: Value, finish: Option<&str>) -> Value {
        json!({
            "id": self.id,
            "object": "chat.completion.chunk",
            "created": self.created,
            "model": model,
            "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }],
        })
    }

    /// The frames of one item of the turn.
    fn frames(&self, item: TurnItem) -> VecDeque<Event> {
        let data = |value: Value| Event::default().data(value.to_string());
        match item {
            TurnItem::Event(TurnEvent::Text(text)) => [data(self.chunk(
                &self.model,
                json!({ "content": text }),
                None,
            ))]
            .into(),
            TurnItem::Event(_) => VecDeque::new(),
            TurnItem::End(result) => match *result {
                Ok(outcome) => {
                    let model = outcome.model.as_deref().unwrap_or(&self.model);
                    let mut last = self.chunk(model, json!({}), Some("stop"));
                    last["usage"] = usage(&outcome);
                    [data(last), Event::default().data("[DONE]")].into()
                }
                Err(error) => [data(OpenAiError::from(error).body())].into(),
            },
        }
    }
}

async fn stream_reply(mut turn: Turn, reply: Reply) -> Result<Response, OpenAiError> {
    // A turn that fails before producing anything gets an HTTP error status.
    let first = match turn.next().await.ok_or_else(stopped)? {
        TurnItem::End(result) => TurnItem::End(Box::new(Ok((*result)?))),
        item => item,
    };
    let frames = reply.frames(first);
    let events = stream::unfold((turn, reply), |(mut turn, reply)| async {
        let item = turn.next().await?;
        let frames = reply.frames(item);
        Some((stream::iter(frames), (turn, reply)))
    })
    .flatten();
    Ok(event_stream(
        stream::iter(frames).chain(events).map(Ok::<_, Infallible>),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: Role, content: &str) -> Message {
        Message {
            role,
            content: content.into(),
        }
    }

    #[test]
    fn messages_split_into_input_history_and_system_text() {
        let found = conversation(vec![
            message(Role::System, "a"),
            message(Role::User, "one"),
            message(Role::Assistant, "two"),
            message(Role::System, "b"),
            message(Role::User, "three"),
        ])
        .unwrap();
        assert_eq!(found.input, "three");
        assert_eq!(found.system.as_deref(), Some("a\n\nb"));
        assert_eq!(found.history.unwrap().len(), 2);

        let alone = conversation(vec![message(Role::User, "hi")]).unwrap();
        assert!(alone.history.is_none() && alone.system.is_none());
        assert!(conversation(vec![message(Role::Assistant, "x")]).is_none());
    }
}
