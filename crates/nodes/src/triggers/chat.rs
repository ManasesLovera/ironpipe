//! The `trigger.chat` step.

use ironpipe_core::{
    Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use super::{check_choice, check_path, check_string, passthrough, path_field, trigger_descriptor};

const ACCESS: &[&str] = &["public", "password"];

struct ChatNode {
    descriptor: NodeDescriptor,
}

impl ChatNode {
    fn new() -> Self {
        Self {
            descriptor: trigger_descriptor(
                "trigger.chat",
                "Chat",
                "Start a run when a visitor sends a message on the chat page.",
                "message-circle",
                vec![
                    path_field(
                        "Part of the URL after /chat/. It is already filled with a random \
                         value; keep it hard to guess, or replace it with a readable path.",
                    ),
                    ParamField::new("welcome_message", "Welcome message", ParamKind::LongText)
                        .default_value("Hi! How can I help?")
                        .help("First message shown to visitors when they open the chat."),
                    ParamField::new(
                        "access",
                        "Access",
                        ParamKind::Select(vec![
                            SelectOption {
                                value: "public",
                                label: "Public",
                            },
                            SelectOption {
                                value: "password",
                                label: "Shared password",
                            },
                        ]),
                    )
                    .default_value("public")
                    .help(
                        "Public lets anyone with the link chat. A shared password asks \
                         visitors for a password first.",
                    ),
                    ParamField::new(
                        "password_credential",
                        "Shared password",
                        ParamKind::Credential("bearer"),
                    )
                    .required()
                    .help("Create a bearer credential whose token is the shared password.")
                    .show_when("access", vec![json!("password")]),
                ],
            ),
        }
    }
}

#[async_trait]
impl Node for ChatNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        check_path(params, &mut issues);
        check_choice(params, "access", ACCESS, &mut issues);
        check_string(
            params,
            "welcome_message",
            "The welcome message must be text.",
            &mut issues,
        );
        check_string(
            params,
            "password_credential",
            "Choose a bearer credential whose token is the shared password.",
            &mut issues,
        );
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
    registry.register(ChatNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::{Value, json};

    use super::*;

    fn node() -> ChatNode {
        ChatNode::new()
    }

    #[tokio::test]
    async fn passes_start_items_through() {
        let node = node();
        let item = Item::new(match json!({"message": "Hello", "session": "s1"}) {
            Value::Object(map) => map,
            _ => panic!("object"),
        });
        let params = json!({"path": "support", "access": "public"});
        let ctx = FakeContext::builder(NodeSpec::new("chat", "trigger.chat").with_params(params))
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
                &FakeContext::builder(NodeSpec::new("chat", "trigger.chat"))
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
    fn validates_path_access_and_messages() {
        let node = node();
        assert!(
            node.validate(&json!({
                "path": "support",
                "welcome_message": "Hi!",
                "access": "public"
            }))
            .is_empty()
        );
        assert!(
            node.validate(&json!({
                "path": "support",
                "access": "password",
                "password_credential": "cred-1"
            }))
            .is_empty()
        );
        let issues = node.validate(&json!({
            "path": "bad path",
            "access": "login",
            "welcome_message": 5,
            "password_credential": 5
        }));
        let paths: Vec<_> = issues.iter().map(|i| i.path.as_str()).collect();
        assert!(paths.contains(&"path"));
        assert!(paths.contains(&"access"));
        assert!(paths.contains(&"welcome_message"));
        assert!(paths.contains(&"password_credential"));
        assert_eq!(node.outputs(&json!({})), ["main"]);
        let mut registry = NodeRegistry::new();
        register(&mut registry);
    }
}
