//! Token budgets and usage records.

use ironpipe_core::{
    Agent, AgentBudget, AgentId, AgentUsage, Clock, UsageBucket,
    store::{AgentUsageStore, StoreError},
};

use crate::client::{ChatRequest, Usage};

/// The reply when a limit is reached and the owner set no message.
pub const DEFAULT_BUDGET_MESSAGE: &str =
    "This assistant has reached its usage limit. Please try again later.";

/// The owner's budget message, or the default.
pub(crate) fn message(agent: &Agent) -> &str {
    agent
        .budget
        .block_message
        .as_deref()
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(DEFAULT_BUDGET_MESSAGE)
}

fn reached(budget: &AgentBudget, usage: &AgentUsage) -> bool {
    let over = |limit: Option<u64>, bucket: UsageBucket| {
        limit.is_some_and(|limit| bucket.tokens_in.saturating_add(bucket.tokens_out) >= limit)
    };
    over(budget.daily_tokens, usage.today) || over(budget.monthly_tokens, usage.month)
}

/// Whether an enabled limit is already reached.
pub(crate) async fn is_reached<S: AgentUsageStore + ?Sized>(
    store: &S,
    agent: &Agent,
    clock: &dyn Clock,
) -> Result<bool, StoreError> {
    if !agent.budget.enabled {
        return Ok(false);
    }
    let usage = store
        .agent_usage(agent.id, clock.now().date_naive())
        .await?;
    Ok(reached(&agent.budget, &usage))
}

/// About four characters make a token.
fn estimate(chars: usize) -> u64 {
    (chars as u64).div_ceil(4)
}

/// The tokens of one model call: the provider's counts, else an estimate.
pub(crate) fn count(
    request: &ChatRequest,
    reply_chars: usize,
    reported: Option<&Usage>,
) -> UsageBucket {
    let tokens_in = reported
        .and_then(|usage| usage.prompt_tokens)
        .unwrap_or_else(|| {
            let messages: usize = request
                .messages
                .iter()
                .map(|message| {
                    let calls: usize = message
                        .tool_calls
                        .iter()
                        .map(|call| call.name.chars().count() + call.arguments.chars().count())
                        .sum();
                    message.content.chars().count() + calls
                })
                .sum();
            let tools: usize = request
                .tools
                .iter()
                .map(|tool| {
                    tool.name.chars().count()
                        + tool.description.chars().count()
                        + tool.parameters.to_string().chars().count()
                })
                .sum();
            estimate(messages + tools)
        });
    let tokens_out = reported
        .and_then(|usage| usage.completion_tokens)
        .unwrap_or_else(|| estimate(reply_chars));
    UsageBucket {
        tokens_in,
        tokens_out,
        requests: 1,
    }
}

/// Adds one call to today's totals.
pub(crate) async fn record<S: AgentUsageStore + ?Sized>(
    store: &S,
    agent_id: AgentId,
    clock: &dyn Clock,
    usage: UsageBucket,
) -> Result<(), StoreError> {
    store
        .add_usage(agent_id, clock.now().date_naive(), usage)
        .await
}
