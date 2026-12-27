//! Tool definitions and tool calls.

use std::{future::Future, time::Duration};

use ironpipe_core::{
    Agent, AgentTool, AgentToolCall, AgentWorkflowRequest, CancellationToken, JsonMap, Workflow,
};
use serde_json::{Value, json};

use super::AgentRuntime;
use crate::client::ToolDefinition;

const WEB_SEARCH: &str = "web_search";
/// Longest wait for one tool call.
const TOOL_TIMEOUT: Duration = Duration::from_secs(120);
/// Most bytes of a workflow result given to the model.
const RESULT_BYTES: usize = 32 * 1024;
const TRUNCATED: &str = "… [truncated]";

/// The trigger a workflow tool starts from: the chosen one, else the first manual, else
/// the first workflow call, else the first trigger. `None` if the workflow has no such
/// trigger. For [`ironpipe_core::AgentWorkflowRunner`] implementations.
#[must_use]
pub fn select_trigger<'a>(workflow: &'a Workflow, chosen: Option<&str>) -> Option<&'a str> {
    let triggers = || {
        workflow
            .nodes
            .iter()
            .filter(|node| node.node_type.starts_with("trigger."))
    };
    let of_type = |kind: &str| triggers().find(|node| node.node_type == kind);
    match chosen {
        Some(id) => triggers().find(|node| node.id == id),
        None => of_type("trigger.manual")
            .or_else(|| of_type("trigger.workflow_call"))
            .or_else(|| triggers().next()),
    }
    .map(|node| node.id.as_str())
}

fn enabled(agent: &Agent) -> impl Iterator<Item = &AgentTool> {
    let search = agent.web_search.enabled;
    agent
        .tools
        .iter()
        // The built-in search keeps its name.
        .filter(move |tool| tool.enabled && !(search && tool.name == WEB_SEARCH))
}

/// The tools the model is told about.
pub(crate) fn definitions(agent: &Agent) -> Vec<ToolDefinition> {
    let mut tools: Vec<ToolDefinition> = enabled(agent)
        .map(|tool| ToolDefinition {
            name: tool.name.clone(),
            description: tool.description.clone(),
            parameters: Value::Object(tool.parameters.clone()),
        })
        .collect();
    if agent.web_search.enabled {
        tools.push(ToolDefinition {
            name: WEB_SEARCH.into(),
            description: "Searches the web and returns titles, addresses, and page text.".into(),
            parameters: json!({
                "type": "object",
                "properties": { "query": { "type": "string" } },
                "required": ["query"],
                "additionalProperties": false,
            }),
        });
    }
    tools
}

/// Cuts `text` to at most [`RESULT_BYTES`] bytes, marking the cut.
fn truncate(mut text: String) -> String {
    if text.len() > RESULT_BYTES {
        let mut end = RESULT_BYTES - TRUNCATED.len();
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(TRUNCATED);
    }
    text
}

/// The result of one call. A failure is told to the model and does not end the turn.
pub(crate) struct ToolOutput {
    pub text: String,
    pub ok: bool,
}

impl AgentRuntime {
    /// Runs `work` until it ends, the time is up, or the turn is cancelled (`None`).
    async fn bounded(
        &self,
        cancel: &CancellationToken,
        work: impl Future<Output = Result<String, String>>,
    ) -> Option<Result<String, String>> {
        let deadline = self.clock.now() + TOOL_TIMEOUT;
        tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            result = work => Some(result),
            () = self.clock.sleep_until(deadline) => {
                Some(Err("The tool took too long and was stopped.".into()))
            }
        }
    }

    /// Runs one tool call; `None` when the turn was cancelled.
    pub(crate) async fn run_tool(
        &self,
        agent: &Agent,
        call: &AgentToolCall,
        cancel: &CancellationToken,
    ) -> Option<ToolOutput> {
        let arguments = if call.arguments.trim().is_empty() {
            Ok(JsonMap::new())
        } else {
            serde_json::from_str::<JsonMap>(&call.arguments)
                .map_err(|_| "The arguments were not a JSON object.".to_owned())
        };
        // Cancelled when this call ends, however it ends.
        let child = cancel.child_token();
        let _guard = child.clone().drop_guard();
        let result = match arguments {
            Err(error) => Err(error),
            Ok(arguments) if agent.web_search.enabled && call.name == WEB_SEARCH => {
                match arguments.get("query").and_then(Value::as_str) {
                    Some(query) if !query.trim().is_empty() => {
                        self.bounded(cancel, self.web_search(agent, query)).await?
                    }
                    _ => Err("Give a `query` text to search for.".into()),
                }
            }
            Ok(arguments) => match enabled(agent).find(|tool| tool.name == call.name) {
                None => Err("There is no tool with this name.".into()),
                Some(tool) => {
                    let request = AgentWorkflowRequest {
                        workflow_id: tool.workflow_id,
                        trigger_node: tool.trigger_node.clone(),
                        arguments,
                        cancel: child,
                    };
                    let run = async {
                        let items = self
                            .workflows
                            .run_workflow(request)
                            .await
                            .map_err(|error| error.message)?;
                        serde_json::to_string(&items)
                            .map(truncate)
                            .map_err(|_| "The workflow result could not be read.".to_owned())
                    };
                    self.bounded(cancel, run).await?
                }
            },
        };
        Some(match result {
            Ok(text) => ToolOutput { text, ok: true },
            Err(error) => ToolOutput {
                text: truncate(format!("Error: {error}")),
                ok: false,
            },
        })
    }
}
