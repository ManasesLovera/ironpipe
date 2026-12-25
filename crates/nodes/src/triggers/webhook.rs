//! The `trigger.webhook` step.

use std::sync::LazyLock;

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamField, ParamIssue, ParamKind, PortMap, async_trait,
};
use serde_json::{Value, json};

use super::{pass_through, select_kind, validate_path, validate_select};

const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE"];
const AUTH_MODES: &[&str] = &["none", "basic", "header", "hmac"];
const RESPONSE_MODES: &[&str] = &["immediate", "last_step", "respond_step"];

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "trigger.webhook",
    version: 1,
    name: "Webhook trigger",
    description: "Starts a workflow when an HTTP request arrives.",
    group: NodeGroup::Trigger,
    icon: "webhook",
    inputs: Vec::new(),
    params: vec![
        ParamField::new("path", "Path", ParamKind::Text)
            .required()
            .once()
            .help(
                "Unique URL segment for /hook/<path>. Generated randomly when a trigger is \
                 created; use letters, numbers, hyphens, or underscores.",
            ),
        ParamField::new(
            "method",
            "HTTP method",
            select_kind(&[
                ("GET", "GET"),
                ("POST", "POST"),
                ("PUT", "PUT"),
                ("PATCH", "PATCH"),
                ("DELETE", "DELETE"),
            ]),
        )
        .required()
        .default_value("POST"),
        ParamField::new(
            "auth",
            "Authentication",
            select_kind(&[
                ("none", "None"),
                ("basic", "Basic auth"),
                ("header", "Header token"),
                ("hmac", "HMAC signature"),
            ]),
        )
        .default_value("none"),
        ParamField::new(
            "credential_basic",
            "Basic auth credential",
            ParamKind::Credential("basic"),
        )
        .required()
        .show_when("auth", vec![json!("basic")]),
        ParamField::new(
            "credential_header",
            "Header token credential",
            ParamKind::Credential("header"),
        )
        .required()
        .show_when("auth", vec![json!("header")]),
        ParamField::new(
            "credential_hmac",
            "HMAC secret credential",
            ParamKind::Credential("header"),
        )
        .required()
        .help("The header name holds the signature header and the value holds the shared secret.")
        .show_when("auth", vec![json!("hmac")]),
        ParamField::new(
            "response_mode",
            "Response mode",
            select_kind(&[
                ("immediate", "Immediate"),
                ("last_step", "Last step"),
                ("respond_step", "Respond step"),
            ]),
        )
        .default_value("immediate"),
    ],
    safe_to_repeat: true,
});

struct WebhookTrigger;

#[async_trait]
impl Node for WebhookTrigger {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = validate_path(params, "path");
        if let Some(issue) = validate_select(params, "method", METHODS) {
            issues.push(issue);
        }
        if let Some(issue) = validate_select(params, "auth", AUTH_MODES) {
            issues.push(issue);
        }
        if let Some(issue) = validate_select(params, "response_mode", RESPONSE_MODES) {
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
    registry.register(WebhookTrigger);
}
