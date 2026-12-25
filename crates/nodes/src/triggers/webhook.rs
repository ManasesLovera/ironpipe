//! The `trigger.webhook` step.

use ironpipe_core::{
    Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use super::{check_choice, check_path, check_string, passthrough, path_field, trigger_descriptor};

const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"];
const AUTHENTICATION: &[&str] = &["none", "basic", "header", "hmac"];
const RESPONSE_MODES: &[&str] = &["immediate", "last_step", "respond_step"];

struct WebhookNode {
    descriptor: NodeDescriptor,
}

impl WebhookNode {
    fn new() -> Self {
        Self {
            descriptor: trigger_descriptor(
                "trigger.webhook",
                "Webhook",
                "Start a run from an HTTP request.",
                "webhook",
                vec![
                    path_field(
                        "Part of the URL after /hook/. It is already filled with a random \
                         value; keep it hard to guess, or replace it with a readable path.",
                    ),
                    ParamField::new(
                        "method",
                        "Method",
                        ParamKind::Select(
                            METHODS
                                .iter()
                                .map(|method| SelectOption {
                                    value: method,
                                    label: method,
                                })
                                .collect(),
                        ),
                    )
                    .default_value("POST")
                    .help("HTTP method the request must use."),
                    ParamField::new(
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
                    .default_value("none")
                    .help("How the caller proves the request is genuine."),
                    ParamField::new(
                        "basic_credential",
                        "Basic credential",
                        ParamKind::Credential("basic"),
                    )
                    .required()
                    .help("The username and password clients must send with Basic auth.")
                    .show_when("authentication", vec![json!("basic")]),
                    ParamField::new(
                        "header_credential",
                        "Header credential",
                        ParamKind::Credential("header"),
                    )
                    .required()
                    .help("Clients must send this header name and value with the request.")
                    .show_when("authentication", vec![json!("header")]),
                    ParamField::new(
                        "hmac_credential",
                        "Signing secret",
                        ParamKind::Credential("bearer"),
                    )
                    .required()
                    .help(
                        "Create a bearer credential whose token is the shared secret used \
                         to sign the raw request body.",
                    )
                    .show_when("authentication", vec![json!("hmac")]),
                    ParamField::new("hmac_header", "Signature header", ParamKind::Text)
                        .required()
                        .default_value("X-Signature")
                        .help("Request header that carries the hex HMAC signature.")
                        .show_when("authentication", vec![json!("hmac")]),
                    ParamField::new(
                        "response_mode",
                        "Response",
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
                    .default_value("immediate")
                    .help(
                        "Immediate replies right away, last_step replies with the last \
                         step's output, and respond_step waits for a Respond step.",
                    ),
                ],
            ),
        }
    }
}

#[async_trait]
impl Node for WebhookNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        check_path(params, &mut issues);
        check_choice(params, "method", METHODS, &mut issues);
        check_choice(params, "authentication", AUTHENTICATION, &mut issues);
        check_choice(params, "response_mode", RESPONSE_MODES, &mut issues);
        for (key, message) in [
            (
                "basic_credential",
                "Choose a basic credential for this webhook.",
            ),
            (
                "header_credential",
                "Choose a header credential for this webhook.",
            ),
            (
                "hmac_credential",
                "Choose a bearer credential whose token is the signing secret.",
            ),
        ] {
            check_string(params, key, message, &mut issues);
        }
        check_string(
            params,
            "hmac_header",
            "The signature header name must be text, such as X-Signature.",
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
    registry.register(WebhookNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::{Value, json};

    use super::*;

    fn node() -> WebhookNode {
        WebhookNode::new()
    }

    #[tokio::test]
    async fn passes_start_items_through() {
        let node = node();
        let params = json!({
            "path": "abc123",
            "method": "POST",
            "authentication": "none",
            "response_mode": "immediate"
        });
        let item = Item::new(match json!({"method": "POST", "body": {"ok": true}}) {
            Value::Object(map) => map,
            _ => panic!("object"),
        });
        let ctx =
            FakeContext::builder(NodeSpec::new("hook", "trigger.webhook").with_params(params))
                .descriptor(node.descriptor())
                .items(vec![item.clone()])
                .build();
        let mut input = PortMap::new();
        input.insert("main".into(), vec![item.clone()]);
        let NodeOutcome::Output(out) = node.execute(&ctx, input).await.expect("run") else {
            panic!("trigger does not suspend");
        };
        assert_eq!(out["main"], [item]);
    }

    #[tokio::test]
    async fn empty_input_gives_empty_main() {
        let node = node();
        let ctx = FakeContext::builder(NodeSpec::new("hook", "trigger.webhook"))
            .descriptor(node.descriptor())
            .build();
        let NodeOutcome::Output(out) = node.execute(&ctx, PortMap::new()).await.expect("run")
        else {
            panic!("trigger does not suspend");
        };
        assert!(out["main"].is_empty());
    }

    #[test]
    fn validates_path_method_and_credentials() {
        let node = node();
        assert!(
            node.validate(&json!({"path": "my-hook_1", "method": "GET"}))
                .is_empty()
        );
        let issues = node.validate(&json!({
            "path": "bad/path",
            "method": "TRACE",
            "authentication": "oauth",
            "response_mode": "later",
            "hmac_header": 5
        }));
        let paths: Vec<_> = issues.iter().map(|issue| issue.path.as_str()).collect();
        assert!(paths.contains(&"path"));
        assert!(paths.contains(&"method"));
        assert!(paths.contains(&"authentication"));
        assert!(paths.contains(&"response_mode"));
        assert!(paths.contains(&"hmac_header"));
        let issues = node.validate(&json!({"path": 5}));
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "path");
        assert_eq!(node.outputs(&json!({})), ["main"]);
        assert!(node.descriptor().inputs.is_empty());
        let mut registry = NodeRegistry::new();
        register(&mut registry);
    }
}
