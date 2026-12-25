//! The `logic.stop` step.

use ironpipe_core::{
    Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap, async_trait,
};
use serde_json::Value;

const DEFAULT_MESSAGE: &str = "Stopped by the workflow.";

struct StopNode {
    descriptor: NodeDescriptor,
}

impl StopNode {
    fn new() -> Self {
        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.stop",
                version: 1,
                name: "Stop with error",
                description: "Stop the run with a custom error message.",
                group: NodeGroup::Logic,
                icon: "octagon-x",
                inputs: vec![ironpipe_core::MAIN_PORT],
                params: vec![
                    ParamField::new("message", "Message", ParamKind::LongText)
                        .required()
                        .expressions()
                        .once()
                        .default_value(DEFAULT_MESSAGE)
                        .help(
                            "Error message shown for the run. Expressions are allowed and \
                             use the first input item. The error is never retried.",
                        ),
                ],
                safe_to_repeat: true,
            },
        }
    }
}

#[async_trait]
impl Node for StopNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        if let Some(object) = params.as_object() {
            match object.get("message") {
                None | Some(Value::Null) | Some(Value::String(_)) => {}
                Some(_) => issues.push(ParamIssue::new(
                    "message",
                    "The message must be text. Write the error message in the Message field.",
                )),
            }
        }
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        Vec::new()
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        _input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let params = ctx.params(0).await?;
        let message = match params.get("message") {
            None | Some(Value::Null) => DEFAULT_MESSAGE.to_owned(),
            Some(Value::String(text)) if text.trim().is_empty() => DEFAULT_MESSAGE.to_owned(),
            Some(Value::String(text)) => text.clone(),
            Some(_) => {
                return Err(NodeError::new(
                    "invalid_params",
                    "The message must be text. Write the error message in the Message field.",
                ));
            }
        };
        Err(NodeError::new("stopped", message))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(StopNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::{Value, json};

    use super::*;

    fn node() -> StopNode {
        StopNode::new()
    }

    fn item(value: Value) -> Item {
        match value {
            Value::Object(map) => Item::new(map),
            _ => panic!("item must be an object"),
        }
    }

    #[tokio::test]
    async fn stops_with_custom_message_and_is_not_retryable() {
        let node = node();
        let params = json!({"message": "Order {{ $json.id }} was rejected"});
        let items = vec![item(json!({"id": 42}))];
        let ctx = FakeContext::builder(NodeSpec::new("stop", "logic.stop").with_params(params))
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        let mut input = PortMap::new();
        input.insert("main".into(), items);
        let error = node.execute(&ctx, input).await.unwrap_err();
        assert_eq!(error.code, "stopped");
        assert_eq!(error.message, "Order 42 was rejected");
        assert!(!error.retryable);
    }

    #[tokio::test]
    async fn uses_default_for_missing_message_and_empty_input() {
        let node = node();
        let ctx = FakeContext::builder(NodeSpec::new("stop", "logic.stop"))
            .descriptor(node.descriptor())
            .build();
        let error = node.execute(&ctx, PortMap::new()).await.unwrap_err();
        assert_eq!(error.code, "stopped");
        assert_eq!(error.message, DEFAULT_MESSAGE);
        assert!(!error.retryable);
    }

    #[tokio::test]
    async fn wrong_message_type_fails_cleanly() {
        let node = node();
        let ctx = FakeContext::builder(
            NodeSpec::new("stop", "logic.stop").with_params(json!({"message": 5})),
        )
        .descriptor(node.descriptor())
        .build();
        let error = node.execute(&ctx, PortMap::new()).await.unwrap_err();
        assert_eq!(error.code, "invalid_params");
        assert!(error.message.contains("must be text"));
    }

    #[test]
    fn has_no_outputs_and_validates_message_type() {
        let node = node();
        assert!(node.outputs(&json!({})).is_empty());
        assert!(node.validate(&json!({"message": "hi"})).is_empty());
        assert!(node.validate(&json!({})).is_empty());
        let issues = node.validate(&json!({"message": []}));
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "message");
        let mut registry = NodeRegistry::new();
        register(&mut registry);
    }
}
