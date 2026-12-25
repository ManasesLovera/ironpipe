//! The `trigger.chat` step.

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use super::{pass_through, trigger_descriptor, trigger_path_field, validate_trigger_path};

struct ChatTrigger {
    descriptor: NodeDescriptor,
}

impl ChatTrigger {
    fn new() -> Self {
        let welcome_message =
            ParamField::new("welcome_message", "Welcome message", ParamKind::LongText)
                .default_value("")
                .help("First message shown when a visitor opens the chat.");

        let access = ParamField::new(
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
        .required()
        .default_value("public");

        let password_credential = ParamField::new(
            "password_credential",
            "Password credential",
            ParamKind::Credential("bearer"),
        )
        .required()
        .help("Credential whose token is used as the shared chat password.")
        .show_when("access", vec![json!("password")]);

        let allowed_origins =
            ParamField::new("allowed_origins", "Allowed origins", ParamKind::Text)
                .default_value("")
                .help("Comma-separated origins allowed to embed the chat widget.");

        Self {
            descriptor: trigger_descriptor(
                "trigger.chat",
                "Chat",
                "Starts a workflow when a visitor sends a message in the public chat page.",
                "message-square",
                vec![
                    trigger_path_field(),
                    welcome_message,
                    access,
                    password_credential,
                    allowed_origins,
                ],
            ),
        }
    }
}

#[async_trait]
impl Node for ChatTrigger {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        validate_trigger_path(params)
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
    registry.register(ChatTrigger::new());
}
