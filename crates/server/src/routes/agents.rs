//! Routes of the `agents` API area: agents, test chat, sessions, and knowledge.

use std::{collections::HashMap, collections::HashSet, convert::Infallible, time::Duration};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderName, HeaderValue, StatusCode},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use futures_util::stream;
use ironpipe_ai::agent::{TurnEvent, TurnRequest};
use ironpipe_core::{
    Agent, AgentChannelId, AgentId, AgentMessage, AgentSession, AgentSessionId, AgentToolId,
    AgentUsage, CancellationToken, KnowledgeFileId, KnowledgeFileMeta, MessageView, SessionView,
    parse_agent_update,
    store::{SessionFilter, SessionPage, StoreError},
    validate_agent,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    agents::{
        AgentChangeKind, Turn, TurnItem, UploadError, add_file, check_references, unique_slug,
    },
    error::{ApiError, ApiJson},
    state::AppState,
};

/// Sessions per page when the caller gives no `limit`.
const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;
/// Longest test chat message in characters.
const MAX_MESSAGE_CHARS: usize = 4_000;
const MAX_SESSION_CHARS: usize = 200;
/// Room for a 2 MiB file in base64, and enough above it to answer with the file limit.
const UPLOAD_BODY_BYTES: usize = 5 * 1024 * 1024;
/// Attempts to find a free slug when others are created at the same time.
const CREATE_ATTEMPTS: u32 = 5;
const TEST_CHANNEL: &str = "test";

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/agents", get(list).post(create))
        .route("/api/agents/{id}", get(read).put(update).delete(remove))
        .route("/api/agents/{id}/chat", post(chat))
        .route("/api/agents/{id}/sessions", get(sessions))
        .route(
            "/api/agents/{id}/sessions/{session_id}",
            get(session).delete(remove_session),
        )
        .route(
            "/api/agents/{id}/knowledge",
            get(knowledge)
                .post(upload)
                .layer(DefaultBodyLimit::max(UPLOAD_BODY_BYTES)),
        )
        .route(
            "/api/agents/{id}/knowledge/{file_id}",
            get(knowledge_file).delete(remove_knowledge_file),
        )
}

#[derive(Serialize)]
struct Detail {
    #[serde(flatten)]
    agent: Agent,
    knowledge: Vec<KnowledgeFileMeta>,
    usage: AgentUsage,
}

async fn detail(state: &AppState, agent: Agent) -> Result<Detail, ApiError> {
    let knowledge = state.store().list_knowledge_files(agent.id).await?;
    let today = state.clock().now().date_naive();
    let usage = state.store().agent_usage(agent.id, today).await?;
    Ok(Detail {
        agent,
        knowledge,
        usage,
    })
}

async fn load(state: &AppState, id: &str) -> Result<Agent, ApiError> {
    let id: AgentId = id.parse().map_err(|_| ApiError::not_found("agent"))?;
    state
        .store()
        .get_agent(id)
        .await?
        .ok_or_else(|| ApiError::not_found("agent"))
}

async fn list(State(state): State<AppState>) -> Result<Json<Vec<Detail>>, ApiError> {
    let agents = state.store().list_agents().await?;
    let mut details = Vec::with_capacity(agents.len());
    for agent in agents {
        details.push(detail(&state, agent).await?);
    }
    Ok(Json(details))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    instructions: String,
}

async fn create(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<CreateBody>,
) -> Result<(StatusCode, Json<Detail>), ApiError> {
    let name = body.name.trim();
    let mut agent = Agent::new(AgentId::new(), name, "agent", state.clock().now());
    agent.description = body.description;
    agent.instructions = body.instructions;
    let issues = validate_agent(&agent.to_update());
    if !issues.is_empty() {
        return Err(invalid(issues));
    }
    let mut attempt = 1;
    let created = loop {
        agent.slug = unique_slug(state.store().as_ref(), name).await?;
        match state.store().create_agent(agent.clone()).await {
            Err(StoreError::AlreadyExists(_)) if attempt < CREATE_ATTEMPTS => attempt += 1,
            result => break result?,
        }
    };
    state.agents().notify(created.id, AgentChangeKind::Created);
    Ok((StatusCode::CREATED, Json(detail(&state, created).await?)))
}

fn invalid(issues: Vec<ironpipe_core::Issue>) -> ApiError {
    let message = match issues.len() {
        1 => "The agent has 1 problem.".to_owned(),
        count => format!("The agent has {count} problems."),
    };
    ApiError::validation(message, issues)
}

async fn read(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Detail>, ApiError> {
    let agent = load(&state, &id).await?;
    Ok(Json(detail(&state, agent).await?))
}

fn stale(current: u64) -> ApiError {
    ApiError::conflict(
        "revision_conflict",
        format!("The agent was changed elsewhere; the current revision is {current}."),
    )
}

async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> Result<Json<Detail>, ApiError> {
    let current = load(&state, &id).await?;
    // Checked first: a stale editor should reload before fixing fields.
    if body
        .get("revision")
        .and_then(Value::as_u64)
        .is_some_and(|revision| revision != current.revision)
    {
        return Err(stale(current.revision));
    }
    let mut update = parse_agent_update(body).map_err(invalid)?;
    update.name = update.name.trim().to_owned();
    let mut issues = validate_agent(&update);
    let timezone = state.timezone().await?;
    let now = state.clock().now();
    issues.extend(check_references(state.store().as_ref(), &update, &timezone, now).await?);
    let taken = state
        .store()
        .find_agent_by_slug(&update.slug)
        .await?
        .is_some_and(|other| other.id != current.id);
    if taken {
        issues.push(slug_taken());
    }
    if !issues.is_empty() {
        return Err(invalid(issues));
    }

    // Only IDs this agent already has are kept.
    let channels: HashSet<AgentChannelId> = current.channels.iter().map(|c| c.id).collect();
    for channel in &mut update.channels {
        if !channels.contains(&channel.id) {
            channel.id = AgentChannelId::new();
        }
    }
    let tools: HashSet<AgentToolId> = current.tools.iter().map(|t| t.id).collect();
    for tool in &mut update.tools {
        if !tools.contains(&tool.id) {
            tool.id = AgentToolId::new();
        }
    }

    let updated = match state.store().update_agent(current.id, update, now).await {
        Ok(agent) => agent,
        Err(StoreError::RevisionConflict { current }) => return Err(stale(current)),
        // Another agent took the slug since the check.
        Err(StoreError::AlreadyExists(_)) => return Err(invalid(vec![slug_taken()])),
        Err(error) => return Err(error.into()),
    };
    state.agents().notify(updated.id, AgentChangeKind::Updated);
    Ok(Json(detail(&state, updated).await?))
}

fn slug_taken() -> ironpipe_core::Issue {
    ironpipe_core::Issue {
        path: "slug".into(),
        node_id: None,
        message: "Another agent already uses this address.".into(),
    }
}

async fn remove(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let agent = load(&state, &id).await?;
    state.store().delete_agent(agent.id).await?;
    state.agents().notify(agent.id, AgentChangeKind::Deleted);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChatBody {
    #[serde(default)]
    session: Option<String>,
    message: String,
}

fn test_session_key(session: Option<&str>) -> String {
    match session.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) if value.starts_with("test:") => value.to_owned(),
        Some(value) => format!("test:{value}"),
        None => format!("test:{}", Uuid::now_v7()),
    }
}

async fn chat(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<ChatBody>,
) -> Result<Response, ApiError> {
    let agent = load(&state, &id).await?;
    let message = body.message.trim();
    if message.is_empty() || message.chars().count() > MAX_MESSAGE_CHARS {
        return Err(ApiError::field("message", "Use 1 to 4000 characters."));
    }
    if body
        .session
        .as_deref()
        .is_some_and(|session| session.chars().count() > MAX_SESSION_CHARS)
    {
        return Err(ApiError::field("session", "Use at most 200 characters."));
    }
    if agent.model.primary.is_none() {
        return Err(ApiError::field(
            "model.primary",
            "Choose a primary model before chatting.",
        ));
    }
    let request = TurnRequest {
        session_key: test_session_key(body.session.as_deref()),
        input: message.to_owned(),
        agent,
        channel: TEST_CHANNEL.into(),
        external_user: None,
        history: None,
        extra_instructions: None,
        // Replaced by the turn.
        cancel: CancellationToken::new(),
    };
    let turn = Turn::start(
        state.agents().runtime().clone(),
        request,
        &state.shutdown_signal(),
    );
    let events = stream::unfold(Some(turn), |turn| async {
        let mut turn = turn?;
        let (data, rest) = match turn.next().await? {
            TurnItem::Event(event) => (chat_event(event), Some(turn)),
            TurnItem::End(result) => {
                let data = match *result {
                    Ok(outcome) => json!({
                        "type": "done",
                        "usage": {
                            "tokens_in": outcome.usage.tokens_in,
                            "tokens_out": outcome.usage.tokens_out,
                        },
                        "model": outcome.model,
                        "message": MessageView::from(outcome.message),
                    }),
                    Err(error) => json!({ "type": "error", "message": error.message }),
                };
                (data, None)
            }
        };
        let event = Event::default().data(data.to_string());
        Some((Ok::<_, Infallible>(event), rest))
    });
    Ok(event_stream(events))
}

fn chat_event(event: TurnEvent) -> Value {
    match event {
        TurnEvent::Text(text) => json!({ "type": "text", "text": text }),
        TurnEvent::ToolStart { name } => json!({ "type": "tool_start", "name": name }),
        TurnEvent::ToolEnd { name, ok } => {
            json!({ "type": "tool_end", "name": name, "ok": ok })
        }
        TurnEvent::Error { message } => json!({ "type": "error", "message": message }),
    }
}

/// An event stream that proxies do not buffer.
pub(super) fn event_stream<S>(events: S) -> Response
where
    S: futures_util::Stream<Item = Result<Event, Infallible>> + Send + 'static,
{
    let keep_alive = KeepAlive::new()
        .interval(Duration::from_secs(15))
        .text("keep-alive");
    let mut response = Sse::new(events).keep_alive(keep_alive).into_response();
    response.headers_mut().insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    response
}

async fn sessions(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<SessionPage>, ApiError> {
    let agent = load(&state, &id).await?;
    let bad_limit = || ApiError::malformed(format!("The limit must be from 1 to {MAX_LIMIT}."));
    let limit = match query.get("limit") {
        Some(text) => text.parse().map_err(|_| bad_limit())?,
        None => DEFAULT_LIMIT,
    };
    if limit == 0 || limit > MAX_LIMIT {
        return Err(bad_limit());
    }
    let offset = match query.get("offset") {
        Some(text) => text
            .parse()
            .map_err(|_| ApiError::malformed("The offset must be a whole number."))?,
        None => 0,
    };
    let filter = SessionFilter {
        channel: query.get("channel").filter(|c| !c.is_empty()).cloned(),
        offset,
        limit,
    };
    Ok(Json(
        state.store().list_agent_sessions(agent.id, &filter).await?,
    ))
}

#[derive(Serialize)]
struct SessionDetail {
    session: SessionView,
    messages: Vec<MessageView>,
}

async fn load_session(state: &AppState, id: &str, sid: &str) -> Result<AgentSession, ApiError> {
    let agent = load(state, id).await?;
    let sid: AgentSessionId = sid.parse().map_err(|_| ApiError::not_found("session"))?;
    state
        .store()
        .get_agent_session(agent.id, sid)
        .await?
        .ok_or_else(|| ApiError::not_found("session"))
}

fn session_view(session: AgentSession, messages: &[AgentMessage]) -> SessionView {
    SessionView {
        id: session.id,
        channel: session.channel,
        session_key: session.session_key,
        title: session.title,
        external_user: session.external_user,
        message_count: messages.len() as u64,
        tokens_in: messages.iter().map(|m| m.tokens_in).sum(),
        tokens_out: messages.iter().map(|m| m.tokens_out).sum(),
        created_at: session.created_at,
        updated_at: session.updated_at,
    }
}

async fn session(
    State(state): State<AppState>,
    Path((id, sid)): Path<(String, String)>,
) -> Result<Json<SessionDetail>, ApiError> {
    let session = load_session(&state, &id, &sid).await?;
    let messages = state
        .store()
        .list_agent_messages(session.agent_id, session.id, None)
        .await?;
    Ok(Json(SessionDetail {
        session: session_view(session, &messages),
        messages: messages.into_iter().map(MessageView::from).collect(),
    }))
}

async fn remove_session(
    State(state): State<AppState>,
    Path((id, sid)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let session = load_session(&state, &id, &sid).await?;
    state
        .store()
        .delete_agent_session(session.agent_id, session.id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn knowledge(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<KnowledgeFileMeta>>, ApiError> {
    let agent = load(&state, &id).await?;
    Ok(Json(state.store().list_knowledge_files(agent.id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UploadBody {
    filename: String,
    content_base64: String,
}

async fn upload(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UploadBody>,
) -> Result<(StatusCode, Json<KnowledgeFileMeta>), ApiError> {
    let agent = load(&state, &id).await?;
    let meta = add_file(
        &state,
        state.agents(),
        agent.id,
        &body.filename,
        body.content_base64,
    )
    .await
    .map_err(|error| match error {
        UploadError::Field(path, message) => ApiError::field(path, message),
        UploadError::Store(error) => error.into(),
        UploadError::Internal(detail) => ApiError::internal(detail),
    })?;
    Ok((StatusCode::CREATED, Json(meta)))
}

fn file_id(text: &str) -> Result<KnowledgeFileId, ApiError> {
    text.parse()
        .map_err(|_| ApiError::not_found("knowledge file"))
}

#[derive(Serialize)]
struct KnowledgeContent {
    meta: KnowledgeFileMeta,
    markdown: String,
}

async fn knowledge_file(
    State(state): State<AppState>,
    Path((id, file)): Path<(String, String)>,
) -> Result<Json<KnowledgeContent>, ApiError> {
    let agent = load(&state, &id).await?;
    let file = state
        .store()
        .get_knowledge_file(agent.id, file_id(&file)?)
        .await?
        .ok_or_else(|| ApiError::not_found("knowledge file"))?;
    Ok(Json(KnowledgeContent {
        meta: file.meta(),
        markdown: file.content,
    }))
}

async fn remove_knowledge_file(
    State(state): State<AppState>,
    Path((id, file)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let agent = load(&state, &id).await?;
    state
        .store()
        .delete_knowledge_file(agent.id, file_id(&file)?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
