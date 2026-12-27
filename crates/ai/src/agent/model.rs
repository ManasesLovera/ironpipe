//! One model call with the agent's ordered fallbacks.

use ironpipe_core::{Agent, CancellationToken, ModelChoice, UsageBucket, store::StoreError};

use super::{AgentRuntime, budget};
use crate::{
    client::{AiClient, ChatRequest, ChatResponse},
    error::AiError,
};

/// Why no model gave a reply.
#[derive(Debug)]
pub(crate) enum CallError {
    /// A budget limit was reached before an attempt.
    Budget,
    Cancelled,
    /// The call failed after text had been sent.
    Interrupted,
    /// A provider refused the request, so other choices were not tried.
    Rejected,
    /// Every choice failed.
    Exhausted,
    Store(StoreError),
}

impl From<StoreError> for CallError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// A successful call.
pub(crate) struct Reply {
    pub response: ChatResponse,
    /// Position of the choice that answered, where later calls start.
    pub choice: usize,
}

/// The primary followed by the fallbacks; empty without a primary.
pub(crate) fn choices(agent: &Agent) -> Vec<&ModelChoice> {
    agent
        .model
        .primary
        .iter()
        .flat_map(|primary| std::iter::once(primary).chain(&agent.model.fallbacks))
        .collect()
}

fn falls_back(error: &AiError) -> bool {
    match error {
        AiError::Provider { status, .. } => matches!(status, 401 | 403 | 408 | 429 | 500..=599),
        AiError::Cancelled => false,
        _ => true,
    }
}

/// Logs the HTTP status and error kind only, never provider text.
fn log_failure(position: usize, error: &AiError) {
    let status = match error {
        AiError::Provider { status, .. } => Some(*status),
        _ => None,
    };
    let kind = match error {
        AiError::Config(_) => "credential",
        AiError::Provider { .. } => "status",
        AiError::Transport(_) => "network",
        AiError::Timeout => "timeout",
        _ => "reply",
    };
    tracing::warn!(choice = position, kind, status, "agent model call failed");
}

impl AgentRuntime {
    async fn client(
        &self,
        choice: &ModelChoice,
        cancel: &CancellationToken,
    ) -> Result<AiClient, AiError> {
        let unusable = || AiError::Config("The model has no usable AI credential.".into());
        let id = choice.credential_id.ok_or_else(unusable)?;
        let credential = self
            .credentials
            .get(&id.to_string())
            .await
            .map_err(|_| unusable())?;
        Ok(AiClient::from_credential(&credential, self.http.clone())?
            .with_timeout(self.model_timeout)
            .with_cancel(cancel.clone()))
    }

    /// Sends `request` to the choices from `start` on until one answers, adding the usage
    /// of every response to `total`. `on_text` gets streamed text; `None` asks for a whole
    /// reply. With `live`, streamed text has reached the user, so a failure after it ends
    /// the call.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn call_models(
        &self,
        agent: &Agent,
        request: &mut ChatRequest,
        start: usize,
        cancel: &CancellationToken,
        live: bool,
        mut on_text: Option<&mut (dyn FnMut(&str) + Send)>,
        total: &mut UsageBucket,
    ) -> Result<Reply, CallError> {
        for (position, choice) in choices(agent).into_iter().enumerate().skip(start) {
            if cancel.is_cancelled() {
                return Err(CallError::Cancelled);
            }
            if budget::is_reached(&*self.store, agent, &*self.clock).await? {
                return Err(CallError::Budget);
            }
            let client = match self.client(choice, cancel).await {
                Ok(client) => client,
                Err(error) => {
                    log_failure(position, &error);
                    continue;
                }
            };
            request.model.clone_from(&choice.model);

            let mut received = 0;
            let result = match on_text.as_deref_mut() {
                Some(on_text) => {
                    client
                        .chat_stream(request, &mut |piece: &str| {
                            received += piece.chars().count();
                            on_text(piece);
                        })
                        .await
                }
                None => client.chat(request).await,
            };
            match result {
                Ok(response) => {
                    let calls: usize = response
                        .tool_calls
                        .iter()
                        .map(|call| call.name.chars().count() + call.arguments.chars().count())
                        .sum();
                    let chars = response.text.chars().count() + calls;
                    let usage = budget::count(request, chars, response.usage.as_ref());
                    self.add_usage(agent, usage, total).await?;
                    if response.text.is_empty() && response.tool_calls.is_empty() {
                        tracing::warn!(choice = position, "agent model reply was empty");
                        continue;
                    }
                    return Ok(Reply {
                        response,
                        choice: position,
                    });
                }
                Err(error) => {
                    // Text that arrived was generated, so it counts.
                    if received > 0 {
                        let usage = budget::count(request, received, None);
                        self.add_usage(agent, usage, total).await?;
                    }
                    if error == AiError::Cancelled {
                        return Err(CallError::Cancelled);
                    }
                    log_failure(position, &error);
                    if live && received > 0 {
                        return Err(CallError::Interrupted);
                    }
                    if !falls_back(&error) {
                        return Err(CallError::Rejected);
                    }
                }
            }
        }
        Err(CallError::Exhausted)
    }

    async fn add_usage(
        &self,
        agent: &Agent,
        usage: UsageBucket,
        total: &mut UsageBucket,
    ) -> Result<(), StoreError> {
        total.tokens_in = total.tokens_in.saturating_add(usage.tokens_in);
        total.tokens_out = total.tokens_out.saturating_add(usage.tokens_out);
        total.requests += usage.requests;
        budget::record(&*self.store, agent.id, &*self.clock, usage).await
    }
}
