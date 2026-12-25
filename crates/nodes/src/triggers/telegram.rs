//! The `trigger.telegram` step.

use std::sync::LazyLock;

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamField, ParamIssue, ParamKind, PortMap, async_trait,
};
use serde_json::Value;

use super::pass_through;

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "trigger.telegram",
    version: 1,
    name: "Telegram trigger",
    description: "Starts a workflow when a Telegram bot receives a message.",
    group: NodeGroup::Trigger,
    icon: "send",
    inputs: Vec::new(),
    params: vec![
        ParamField::new(
            "credential",
            "Telegram bot credential",
            ParamKind::Credential("telegram"),
        )
        .required(),
        ParamField::new("allowed_chats", "Allowed chat IDs", ParamKind::Text)
            .default_value("")
            .help("Comma-separated chat IDs. Leave empty to allow messages from any chat."),
        ParamField::new("commands", "Commands", ParamKind::Text)
            .default_value("")
            .help("Optional comma-separated commands, such as /start, /help."),
    ],
    safe_to_repeat: true,
});

struct TelegramTrigger;

#[async_trait]
impl Node for TelegramTrigger {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        if let Some(raw) = params.get("allowed_chats").and_then(Value::as_str) {
            for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if part.parse::<i64>().is_err() {
                    issues.push(ParamIssue::new(
                        "allowed_chats",
                        format!("{part:?} is not a valid Telegram chat ID. Use whole numbers."),
                    ));
                }
            }
        }
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![MAIN_PORT.to_owned()]
    }

    async fn execute(
        &self,
        _ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        pass_through(input)
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(TelegramTrigger);
}
