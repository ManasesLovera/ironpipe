//! The `trigger.telegram` step.

use ironpipe_core::{
    Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap, async_trait,
};
use serde_json::Value;

use super::{check_string, passthrough, trigger_descriptor};

struct TelegramNode {
    descriptor: NodeDescriptor,
}

impl TelegramNode {
    fn new() -> Self {
        Self {
            descriptor: trigger_descriptor(
                "trigger.telegram",
                "Telegram",
                "Start a run when a Telegram bot receives a message.",
                "send",
                vec![
                    ParamField::new(
                        "credential",
                        "Telegram credential",
                        ParamKind::Credential("telegram"),
                    )
                    .required()
                    .help("Bot token stored as a Telegram credential."),
                    ParamField::new(
                        "allowed_chats",
                        "Allowed chats",
                        ParamKind::List(vec![
                            ParamField::new("chat_id", "Chat ID", ParamKind::Text)
                                .required()
                                .help(
                                    "Numeric chat ID, such as 123456789 or \
                                     -1001234567890. Send the bot a message to find it.",
                                ),
                        ]),
                    )
                    .required()
                    .help(
                        "Only messages from these chats start the workflow. Add at least \
                         one chat so strangers cannot run it.",
                    ),
                    ParamField::new(
                        "commands",
                        "Commands",
                        ParamKind::List(vec![
                            ParamField::new("command", "Command", ParamKind::Text)
                                .required()
                                .help("Command to listen for, such as /start."),
                        ]),
                    )
                    .help(
                        "Leave empty to react to every message. Otherwise only messages \
                         that begin with one of these commands start the workflow.",
                    ),
                ],
            ),
        }
    }
}

fn valid_chat_id(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn valid_command(text: &str) -> bool {
    match text.strip_prefix('/') {
        Some(name) => {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        None => false,
    }
}

#[async_trait]
impl Node for TelegramNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        check_string(
            params,
            "credential",
            "Choose a Telegram credential for the bot.",
            &mut issues,
        );
        for (key, field, check, message) in [
            (
                "allowed_chats",
                "chat_id",
                valid_chat_id as fn(&str) -> bool,
                "Use a numeric chat ID, such as 123456789 or -1001234567890.",
            ),
            (
                "commands",
                "command",
                valid_command as fn(&str) -> bool,
                "Use a command that starts with /, such as /start.",
            ),
        ] {
            match params.get(key) {
                None | Some(Value::Null) => {}
                Some(Value::Array(entries)) => {
                    let mut seen: Vec<String> = Vec::new();
                    for (i, entry) in entries.iter().enumerate() {
                        let Some(object) = entry.as_object() else {
                            // The core validator reports non-object list entries.
                            continue;
                        };
                        let prefix = format!("{key}[{i}]");
                        match object.get(field) {
                            None | Some(Value::Null) => {}
                            Some(Value::String(raw)) => {
                                let value = raw.trim();
                                if value.is_empty() {
                                    // The core validator reports blank required fields.
                                    continue;
                                }
                                if !check(value) {
                                    issues.push(ParamIssue::new(
                                        format!("{prefix}.{field}"),
                                        message,
                                    ));
                                } else if seen.iter().any(|known| known == value) {
                                    issues.push(ParamIssue::new(
                                        format!("{prefix}.{field}"),
                                        format!("{value:?} appears twice. Remove the duplicate."),
                                    ));
                                } else {
                                    seen.push(value.to_owned());
                                }
                            }
                            Some(_) => {
                                issues.push(ParamIssue::new(format!("{prefix}.{field}"), message))
                            }
                        }
                    }
                }
                Some(Value::String(text)) if key == "allowed_chats" && text.trim().is_empty() => {
                    // The core validator reports blank required fields.
                }
                Some(_) => issues.push(ParamIssue::new(key, "This setting must be a list.")),
            }
        }
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec!["main".into()]
    }

    async fn execute(
        &self,
        _ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        passthrough(input)
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(TelegramNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::{Value, json};

    use super::*;

    fn node() -> TelegramNode {
        TelegramNode::new()
    }

    #[tokio::test]
    async fn passes_start_items_through() {
        let node = node();
        let item = Item::new(match json!({"chat_id": 123, "text": "/start"}) {
            Value::Object(map) => map,
            _ => panic!("object"),
        });
        let params = json!({
            "credential": "cred-1",
            "allowed_chats": [{"chat_id": "123"}]
        });
        let ctx =
            FakeContext::builder(NodeSpec::new("bot", "trigger.telegram").with_params(params))
                .descriptor(node.descriptor())
                .items(vec![item.clone()])
                .build();
        let mut input = PortMap::new();
        input.insert("main".into(), vec![item.clone()]);
        let NodeOutcome::Output(out) = node.execute(&ctx, input).await.expect("run") else {
            panic!("trigger does not suspend");
        };
        assert_eq!(out["main"], [item]);
        let NodeOutcome::Output(out) = node
            .execute(
                &FakeContext::builder(NodeSpec::new("bot", "trigger.telegram"))
                    .descriptor(node.descriptor())
                    .build(),
                PortMap::new(),
            )
            .await
            .expect("run")
        else {
            panic!("trigger does not suspend");
        };
        assert!(out["main"].is_empty());
    }

    #[test]
    fn validates_credential_chats_and_commands() {
        let node = node();
        assert!(
            node.validate(&json!({
                "credential": "cred-1",
                "allowed_chats": [{"chat_id": "123"}, {"chat_id": "-1001234567890"}],
                "commands": [{"command": "/start"}]
            }))
            .is_empty()
        );
        let issues = node.validate(&json!({
            "credential": 5,
            "allowed_chats": [
                {"chat_id": "abc"},
                {"chat_id": "123"},
                {"chat_id": "123"}
            ],
            "commands": [{"command": "start"}]
        }));
        let paths: Vec<_> = issues.iter().map(|i| i.path.as_str()).collect();
        assert!(paths.contains(&"credential"));
        assert!(paths.contains(&"allowed_chats[0].chat_id"));
        assert!(paths.contains(&"allowed_chats[2].chat_id"));
        assert!(paths.contains(&"commands[0].command"));
        let issues = node.validate(&json!({"allowed_chats": "123"}));
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "allowed_chats");
        assert_eq!(node.outputs(&json!({})), ["main"]);
        let mut registry = NodeRegistry::new();
        register(&mut registry);
    }
}
