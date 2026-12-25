//! The `trigger.telegram` step.

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap, async_trait,
};
use serde_json::Value;

use super::{pass_through, trigger_descriptor};

struct TelegramTrigger {
    descriptor: NodeDescriptor,
}

impl TelegramTrigger {
    fn new() -> Self {
        let credential = ParamField::new(
            "credential",
            "Bot credential",
            ParamKind::Credential("telegram"),
        )
        .required();

        let allowed_chats = ParamField::new("allowed_chats", "Allowed chat IDs", ParamKind::Text)
            .default_value("")
            .help("Comma-separated chat IDs allowed to start this workflow. Leave empty for any chat.");

        let commands = ParamField::new("commands", "Commands", ParamKind::Text)
            .default_value("")
            .help(
                "Comma-separated bot commands such as /start, /help. Leave empty for all messages.",
            );

        Self {
            descriptor: trigger_descriptor(
                "trigger.telegram",
                "Telegram trigger",
                "Starts a workflow when a Telegram bot receives a message.",
                "send",
                vec![credential, allowed_chats, commands],
            ),
        }
    }
}

#[async_trait]
impl Node for TelegramTrigger {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        if let Some(raw) = params.get("allowed_chats").and_then(Value::as_str) {
            for part in raw.split(',') {
                let id = part.trim();
                if !id.is_empty() && id.parse::<i64>().is_err() {
                    issues.push(ParamIssue::new(
                        "allowed_chats",
                        format!("{id:?} is not a valid Telegram chat ID. Use whole numbers separated by commas."),
                    ));
                    break;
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
        Ok(pass_through(input))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(TelegramTrigger::new());
}
