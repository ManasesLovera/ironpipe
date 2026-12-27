//! Turns stored messages into a prompt that providers accept.

use ironpipe_core::{AgentMessage, AgentRole};

use crate::client::PromptMessage;

/// The stored error of a turn that an input guardrail blocked.
pub(crate) const INPUT_BLOCKED: &str = "Blocked by an input guardrail.";

fn input_blocked(message: &AgentMessage) -> bool {
    message.role == AgentRole::Assistant && message.error.as_deref() == Some(INPUT_BLOCKED)
}

/// Builds the prompt for a window of stored messages.
///
/// A window can start or end inside a tool exchange, and providers reject a call without
/// its result or a result without its call, so only complete exchanges are kept. Blocked
/// input and its reply are left out, so that it never reaches the model.
pub(crate) fn prompt(messages: &[AgentMessage]) -> Vec<PromptMessage> {
    let mut used = vec![false; messages.len()];
    let mut out = Vec::with_capacity(messages.len());
    for (i, message) in messages.iter().enumerate() {
        match message.role {
            AgentRole::User => {
                let blocked = messages[i + 1..]
                    .iter()
                    .find(|next| next.role != AgentRole::Tool)
                    .is_some_and(input_blocked);
                if !blocked {
                    out.push(PromptMessage::user(&message.content));
                }
            }
            AgentRole::Assistant if input_blocked(message) => {}
            AgentRole::Assistant => {
                let results: Option<Vec<usize>> = message
                    .tool_calls
                    .iter()
                    .map(|call| {
                        let found = (i + 1..messages.len()).find(|&j| {
                            !used[j]
                                && messages[j].role == AgentRole::Tool
                                && messages[j].tool_call_id.as_deref() == Some(&call.id)
                        })?;
                        used[found] = true;
                        Some(found)
                    })
                    .collect();
                match results {
                    Some(results) if !results.is_empty() => {
                        out.push(PromptMessage::tool_request(
                            &message.content,
                            message.tool_calls.clone(),
                        ));
                        out.extend(message.tool_calls.iter().zip(results).map(|(call, j)| {
                            PromptMessage::tool_result(&call.id, &messages[j].content)
                        }));
                    }
                    _ if !message.content.is_empty() => {
                        out.push(PromptMessage::assistant(&message.content));
                    }
                    _ => {}
                }
            }
            // Results are placed with their calls.
            AgentRole::Tool => {}
        }
    }
    out
}
