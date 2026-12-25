//! The `trigger.chat` step.

use std::sync::LazyLock;

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamField, ParamIssue, ParamKind, PortMap, async_trait,
};
use serde_json::{Value, json};

use super::{pass_through, select_kind, validate_path, validate_select};

const ACCESS_MODES: &[&str] = &["public", "password"];

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "trigger.chat",
    version: 1,
    name: "Chat trigger",
    description: "Starts a workflow when a visitor sends a message on a chat page.",
    group: NodeGroup::Trigger,
    icon: "message-circle",
    inputs: Vec::new(),
    params: vec![
        ParamField::new("path", "Path", ParamKind::Text)
            .required()
            .once()
            .help(
                "Unique URL segment for /chat/<path>. Generated randomly when a trigger is \
                 created; use letters, numbers, hyphens, or underscores.",
            ),
        ParamField::new("title", "Title", ParamKind::Text).default_value("Chat"),
        ParamField::new("welcome_message", "Welcome message", ParamKind::LongText)
            .default_value(""),
        ParamField::new(
            "access",
            "Access",
            select_kind(&[("public", "Public"), ("password", "Shared password")]),
        )
        .default_value("public"),
        ParamField::new(
            "access_credential",
            "Password credential",
            ParamKind::Credential("header"),
        )
        .required()
        .help("Stores the shared password without putting a secret in the workflow file.")
        .show_when("access", vec![json!("password")]),
        ParamField::new("allowed_origins", "Allowed embed origins", ParamKind::Text)
            .default_value("")
            .help("Comma-separated origins allowed to embed the chat widget."),
    ],
    safe_to_repeat: true,
});

struct ChatTrigger;

#[async_trait]
impl Node for ChatTrigger {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = validate_path(params, "path");
        if let Some(issue) = validate_select(params, "access", ACCESS_MODES) {
            issues.push(issue);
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
    registry.register(ChatTrigger);
}
