//! The order of one turn.

use chrono::{DateTime, Utc};
use ironpipe_core::{
    Agent, AgentMessage, AgentMessageId, AgentRole, AgentSession, AgentSessionId, UsageBucket,
    store::StoreError,
};

use super::{
    AgentRuntime, HistoryRole, TurnError, TurnErrorKind, TurnEvent, TurnOutcome, TurnRequest,
    TurnStatus, budget,
    guardrails::{self, Block},
    history,
    model::{self, CallError},
    tools,
};
use crate::{
    client::{ChatRequest, PromptMessage},
    error::truncate_chars,
};

/// Most model calls of the tool loop.
const MAX_ROUNDS: usize = 8;
const KNOWLEDGE_CHUNKS: u32 = 4;
const CHUNK_CHARS: usize = 1_199;
const TITLE_CHARS: usize = 80;
const OUTPUT_BLOCKED: &str = "Blocked by an output guardrail.";
const BUDGET_REACHED: &str = "Token budget reached.";

type Sink<'a> = &'a mut (dyn FnMut(TurnEvent) + Send);

/// Why a turn has no model reply.
enum Stop {
    Blocked {
        message: String,
        error: &'static str,
    },
    Budget,
    Failed(TurnErrorKind, &'static str),
}

impl From<StoreError> for Stop {
    fn from(error: StoreError) -> Self {
        tracing::error!(%error, "agent turn storage failed");
        Self::Failed(
            TurnErrorKind::Storage,
            "The conversation could not be saved.",
        )
    }
}

fn cancelled() -> Stop {
    Stop::Failed(TurnErrorKind::Cancelled, "The request was cancelled.")
}

impl From<CallError> for Stop {
    fn from(error: CallError) -> Self {
        match error {
            CallError::Budget => Self::Budget,
            CallError::Cancelled => cancelled(),
            CallError::Interrupted => Self::Failed(
                TurnErrorKind::Interrupted,
                "The reply was interrupted. Please try again.",
            ),
            CallError::Rejected => Self::Failed(
                TurnErrorKind::Model,
                "The AI provider rejected the request. Check the model settings.",
            ),
            CallError::Exhausted => Self::Failed(
                TurnErrorKind::Model,
                "No AI model could answer. Check the model settings and try again.",
            ),
            CallError::Store(error) => error.into(),
        }
    }
}

/// The messages written by a turn and what they cost.
struct Record {
    agent_id: ironpipe_core::AgentId,
    session_id: AgentSessionId,
    /// Times never go back, so stored order is turn order.
    latest: DateTime<Utc>,
    messages: Vec<AgentMessage>,
    usage: UsageBucket,
    /// Usage that no stored message carries yet.
    unassigned: (u64, u64),
}

impl Record {
    fn message(&self, role: AgentRole, content: String) -> AgentMessage {
        AgentMessage {
            id: AgentMessageId::new(),
            agent_id: self.agent_id,
            session_id: self.session_id,
            role,
            content,
            tool_calls: Vec::new(),
            tool_call_id: None,
            name: None,
            model: None,
            tokens_in: 0,
            tokens_out: 0,
            error: None,
            created_at: self.latest,
        }
    }

    /// Takes the usage since the last assistant message.
    fn charge(&mut self, message: &mut AgentMessage) {
        (message.tokens_in, message.tokens_out) = std::mem::take(&mut self.unassigned);
    }
}

/// Counts what a model call added to the turn.
fn spent(record: &mut Record, before: UsageBucket) {
    record.unassigned.0 += record.usage.tokens_in - before.tokens_in;
    record.unassigned.1 += record.usage.tokens_out - before.tokens_out;
}

struct Answer {
    text: String,
    model: String,
}

impl AgentRuntime {
    /// Runs one turn and stores it. A blocked or budget-stopped turn is a successful
    /// outcome whose reply is the block or budget message.
    ///
    /// Cancel with [`TurnRequest::cancel`] rather than dropping the future, so that the
    /// end of the turn is still stored.
    ///
    /// # Errors
    ///
    /// Returns [`TurnError`] when no reply could be produced or stored. The user message
    /// and an assistant message with the error are stored first, when storage works.
    pub async fn run_turn(
        &self,
        request: TurnRequest,
        sink: &mut (dyn FnMut(TurnEvent) + Send),
    ) -> Result<TurnOutcome, TurnError> {
        match self.turn(request, sink).await {
            Ok(outcome) => Ok(outcome),
            Err(error) => {
                sink(TurnEvent::Error {
                    message: error.message.clone(),
                });
                Err(error)
            }
        }
    }

    async fn turn(&self, request: TurnRequest, sink: Sink<'_>) -> Result<TurnOutcome, TurnError> {
        let storage = |error: StoreError| {
            tracing::error!(%error, "agent turn storage failed");
            TurnError {
                kind: TurnErrorKind::Storage,
                message: "The conversation could not be saved.".into(),
            }
        };
        let agent = &request.agent;
        // Local rules run first: they give the text that is safe to store.
        let input = guardrails::check(&request.input, &agent.guardrails.input);

        let now = self.clock.now();
        let session = self
            .store
            .find_or_create_agent_session(AgentSession {
                id: AgentSessionId::new(),
                agent_id: agent.id,
                channel: request.channel.clone(),
                session_key: request.session_key.clone(),
                title: truncate_chars(input.text.trim(), TITLE_CHARS),
                external_user: request.external_user.clone(),
                created_at: now,
                updated_at: now,
            })
            .await
            .map_err(storage)?;

        // History is read before the new message is added.
        let earlier = match &request.history {
            Some(history) => history
                .iter()
                .map(|message| match message.role {
                    HistoryRole::User => PromptMessage::user(&message.content),
                    HistoryRole::Assistant => PromptMessage::assistant(&message.content),
                })
                .collect(),
            None if agent.memory.enabled && agent.memory.limit > 0 => {
                let stored = self
                    .store
                    .list_agent_messages(agent.id, session.id, Some(agent.memory.limit))
                    .await
                    .map_err(storage)?;
                history::prompt(&stored)
            }
            None => Vec::new(),
        };

        let mut record = Record {
            agent_id: agent.id,
            session_id: session.id,
            latest: now.max(session.updated_at),
            messages: Vec::new(),
            usage: UsageBucket::default(),
            unassigned: (0, 0),
        };
        let user = record.message(AgentRole::User, input.text.clone());
        self.append(&mut record, user).await.map_err(storage)?;

        let result = self
            .answer(&request, &input, earlier, &mut record, sink)
            .await;

        let mut failure = None;
        let (text, model, status, error) = match result {
            Ok(answer) => {
                let output = guardrails::check(&answer.text, &agent.guardrails.output);
                let buffered = guardrails::is_active(&agent.guardrails.output);
                let (text, status, error) = if output.block.is_some() {
                    let text = agent.guardrails.block_message.clone();
                    (text, TurnStatus::Blocked, Some(OUTPUT_BLOCKED))
                } else {
                    (output.text, TurnStatus::Completed, None)
                };
                if buffered {
                    sink(TurnEvent::Text(text.clone()));
                }
                (text, Some(answer.model), status, error)
            }
            Err(Stop::Blocked { message, error }) => {
                sink(TurnEvent::Text(message.clone()));
                (message, None, TurnStatus::Blocked, Some(error))
            }
            Err(Stop::Budget) => {
                let message = budget::message(agent).to_owned();
                sink(TurnEvent::Text(message.clone()));
                (
                    message,
                    None,
                    TurnStatus::BudgetStopped,
                    Some(BUDGET_REACHED),
                )
            }
            Err(Stop::Failed(kind, message)) => {
                failure = Some(TurnError {
                    kind,
                    message: message.into(),
                });
                (
                    message.to_owned(),
                    None,
                    TurnStatus::Completed,
                    Some(message),
                )
            }
        };

        let mut reply = record.message(AgentRole::Assistant, text.clone());
        reply.model.clone_from(&model);
        reply.error = error.map(str::to_owned);
        record.charge(&mut reply);
        let stored = self.append(&mut record, reply.clone()).await;
        if let Some(failure) = failure {
            if let Err(error) = stored {
                tracing::error!(%error, "agent turn storage failed");
            }
            return Err(failure);
        }
        stored.map_err(storage)?;
        if let Some(last) = record.messages.last() {
            reply.clone_from(last);
        }
        Ok(TurnOutcome {
            message: reply,
            text,
            model,
            usage: record.usage,
            messages: record.messages,
            status,
        })
    }

    async fn append(
        &self,
        record: &mut Record,
        mut message: AgentMessage,
    ) -> Result<(), StoreError> {
        record.latest = record.latest.max(self.clock.now());
        message.created_at = record.latest;
        self.store.append_agent_message(message.clone()).await?;
        record.messages.push(message);
        Ok(())
    }

    /// Asks the classifier whether the text is off topic. Only a plain `no` blocks.
    async fn off_topic(
        &self,
        request: &TurnRequest,
        text: &str,
        record: &mut Record,
    ) -> Result<bool, Stop> {
        let agent = &request.agent;
        let rule = &agent.guardrails.input.topical_alignment;
        if !rule.enabled || rule.topics.is_empty() {
            return Ok(false);
        }
        let system = format!(
            "You check whether a message fits the allowed topics. Reply with only yes or no.\n\
             Allowed topics:\n- {}",
            rule.topics.join("\n- ")
        );
        let mut chat = ChatRequest::new(
            "",
            vec![PromptMessage::system(system), PromptMessage::user(text)],
        );
        chat.temperature = Some(0.0);
        let before = record.usage;
        let result = self
            .call_models(
                agent,
                &mut chat,
                0,
                &request.cancel,
                false,
                None,
                &mut record.usage,
            )
            .await;
        spent(record, before);
        match result {
            Ok(reply) => Ok(reply
                .response
                .text
                .trim_matches(|c: char| !c.is_alphanumeric())
                .eq_ignore_ascii_case("no")),
            Err(CallError::Rejected | CallError::Exhausted) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// The system prompt: instructions and the knowledge found for the input.
    async fn system_prompt(&self, request: &TurnRequest, text: &str) -> Result<String, StoreError> {
        let agent: &Agent = &request.agent;
        let mut parts = Vec::new();
        if !agent.instructions.trim().is_empty() {
            parts.push(agent.instructions.clone());
        }
        if let Some(extra) = request
            .extra_instructions
            .as_deref()
            .filter(|extra| !extra.trim().is_empty())
        {
            parts.push(format!(
                "Additional instructions from the API client:\n{extra}"
            ));
        }
        let hits = self
            .store
            .search_chunks(agent.id, text, KNOWLEDGE_CHUNKS)
            .await?;
        if !hits.is_empty() {
            let mut knowledge = String::from("Knowledge");
            for hit in hits {
                knowledge.push_str("\n\n");
                knowledge.push_str(&truncate_chars(&hit.chunk.text, CHUNK_CHARS));
            }
            parts.push(knowledge);
        }
        Ok(parts.join("\n\n"))
    }

    /// Everything between storing the user message and storing the reply.
    async fn answer(
        &self,
        request: &TurnRequest,
        input: &guardrails::Verdict,
        earlier: Vec<PromptMessage>,
        record: &mut Record,
        sink: Sink<'_>,
    ) -> Result<Answer, Stop> {
        let agent = &request.agent;
        if request.cancel.is_cancelled() {
            return Err(cancelled());
        }
        if budget::is_reached(&*self.store, agent, &*self.clock).await? {
            return Err(Stop::Budget);
        }
        let blocked = |message| Stop::Blocked {
            message,
            error: history::INPUT_BLOCKED,
        };
        match input.block {
            Some(Block::TooLong(max)) => {
                return Err(blocked(format!(
                    "That message is too long. Send at most {max} characters."
                )));
            }
            Some(Block::Rule) => return Err(blocked(agent.guardrails.block_message.clone())),
            None => {}
        }
        if model::choices(agent).is_empty() {
            return Err(Stop::Failed(
                TurnErrorKind::NoModel,
                "This agent has no model yet. Choose a primary model in its settings.",
            ));
        }
        if self.off_topic(request, &input.text, record).await? {
            return Err(blocked(agent.guardrails.block_message.clone()));
        }

        let system = self.system_prompt(request, &input.text).await?;
        let mut messages = Vec::with_capacity(earlier.len() + 2);
        if !system.is_empty() {
            messages.push(PromptMessage::system(system));
        }
        messages.extend(earlier);
        messages.push(PromptMessage::user(&input.text));
        let mut chat = ChatRequest::new("", messages);
        chat.temperature = Some(agent.model.temperature);
        chat.max_output_tokens = agent.model.max_output_tokens;
        chat.tools = tools::definitions(agent);

        // Text that must be checked is held back.
        let live = !guardrails::is_active(&agent.guardrails.output);
        let mut choice = 0;
        for round in 1..=MAX_ROUNDS {
            let before = record.usage;
            let mut on_text = |piece: &str| {
                if live {
                    sink(TurnEvent::Text(piece.to_owned()));
                }
            };
            let result = self
                .call_models(
                    agent,
                    &mut chat,
                    choice,
                    &request.cancel,
                    live,
                    Some(&mut on_text),
                    &mut record.usage,
                )
                .await;
            spent(record, before);
            let reply = result?;
            choice = reply.choice;
            let response = reply.response;
            if response.tool_calls.is_empty() {
                return Ok(Answer {
                    text: response.text,
                    model: response.model,
                });
            }
            if round == MAX_ROUNDS {
                break;
            }

            let output = guardrails::check(&response.text, &agent.guardrails.output);
            let stored_text = if output.block.is_some() {
                String::new()
            } else {
                output.text
            };
            let mut request_message = record.message(AgentRole::Assistant, stored_text);
            request_message.tool_calls.clone_from(&response.tool_calls);
            request_message.model = Some(response.model);
            record.charge(&mut request_message);
            self.append(record, request_message).await?;
            chat.messages.push(PromptMessage::tool_request(
                response.text,
                response.tool_calls.clone(),
            ));

            for call in response.tool_calls {
                if request.cancel.is_cancelled() {
                    return Err(cancelled());
                }
                sink(TurnEvent::ToolStart {
                    name: call.name.clone(),
                });
                let output = self
                    .run_tool(agent, &call, &request.cancel)
                    .await
                    .ok_or_else(cancelled)?;
                sink(TurnEvent::ToolEnd {
                    name: call.name.clone(),
                    ok: output.ok,
                });
                let mut result = record.message(AgentRole::Tool, output.text.clone());
                result.tool_call_id = Some(call.id.clone());
                result.name = Some(call.name);
                self.append(record, result).await?;
                chat.messages
                    .push(PromptMessage::tool_result(call.id, output.text));
            }
        }
        Err(Stop::Failed(
            TurnErrorKind::TooManyToolRounds,
            "The assistant used too many tool steps and was stopped.",
        ))
    }
}
