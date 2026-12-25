//! The `trigger.webhook` step.

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use super::{pass_through, trigger_descriptor, trigger_path_field, validate_trigger_path};

struct WebhookTrigger {
    descriptor: NodeDescriptor,
}

impl WebhookTrigger {
    fn new() -> Self {
        let method = ParamField::new(
            "method",
            "HTTP method",
            ParamKind::Select(vec![
                SelectOption {
                    value: "POST",
                    label: "POST",
                },
                SelectOption {
                    value: "GET",
                    label: "GET",
                },
                SelectOption {
                    value: "PUT",
                    label: "PUT",
                },
                SelectOption {
                    value: "PATCH",
                    label: "PATCH",
                },
                SelectOption {
                    value: "DELETE",
                    label: "DELETE",
                },
                SelectOption {
                    value: "ANY",
                    label: "Any method",
                },
            ]),
        )
        .required()
        .default_value("POST");

        let authentication = ParamField::new(
            "authentication",
            "Authentication",
            ParamKind::Select(vec![
                SelectOption {
                    value: "none",
                    label: "None",
                },
                SelectOption {
                    value: "basic",
                    label: "Basic auth",
                },
                SelectOption {
                    value: "header",
                    label: "Header token",
                },
                SelectOption {
                    value: "hmac",
                    label: "HMAC signature",
                },
            ]),
        )
        .required()
        .default_value("none");

        let auth_credential = ParamField::new(
            "auth_credential",
            "Basic credential",
            ParamKind::Credential("basic"),
        )
        .required()
        .show_when("authentication", vec![json!("basic")]);

        let header_credential = ParamField::new(
            "header_credential",
            "Header credential",
            ParamKind::Credential("header"),
        )
        .required()
        .show_when("authentication", vec![json!("header")]);

        let hmac_credential = ParamField::new(
            "hmac_credential",
            "HMAC credential",
            ParamKind::Credential("header"),
        )
        .required()
        .help("Header name carrying the signature and the shared secret used to verify it.")
        .show_when("authentication", vec![json!("hmac")]);

        let response_mode = ParamField::new(
            "response_mode",
            "Response mode",
            ParamKind::Select(vec![
                SelectOption {
                    value: "immediate",
                    label: "Immediate",
                },
                SelectOption {
                    value: "last_step",
                    label: "Last step output",
                },
                SelectOption {
                    value: "respond_step",
                    label: "Respond step",
                },
            ]),
        )
        .required()
        .default_value("immediate");

        let cors_origins = ParamField::new("cors_origins", "Allowed origins", ParamKind::Text)
            .default_value("")
            .help("Comma-separated origins for browser requests. Leave empty to disable CORS.");

        Self {
            descriptor: trigger_descriptor(
                "trigger.webhook",
                "Webhook",
                "Starts a workflow when an HTTP request arrives.",
                "webhook",
                vec![
                    trigger_path_field(),
                    method,
                    authentication,
                    auth_credential,
                    header_credential,
                    hmac_credential,
                    response_mode,
                    cors_origins,
                ],
            ),
        }
    }
}

#[async_trait]
impl Node for WebhookTrigger {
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
    registry.register(WebhookTrigger::new());
}
