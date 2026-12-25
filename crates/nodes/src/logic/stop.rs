//! The `logic.stop` step.

use std::sync::LazyLock;

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamField, ParamKind, PortMap, async_trait,
};
use serde_json::Value;

use crate::conditions::value_type_name;

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "logic.stop",
    version: 1,
    name: "Stop with error",
    description: "Stops the workflow run with a custom error message.",
    group: NodeGroup::Logic,
    icon: "octagon-x",
    inputs: vec![MAIN_PORT],
    params: vec![
        ParamField::new("message", "Error message", ParamKind::Text)
            .required()
            .expressions()
            .default_value("Stopped by workflow."),
    ],
    safe_to_repeat: true,
});

struct StopNode;

#[async_trait]
impl Node for StopNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        Vec::new()
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        _input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let resolved = ctx.params(0).await?;
        let message = match resolved.get("message") {
            Some(Value::String(text)) if !text.trim().is_empty() => text.clone(),
            Some(Value::String(_)) | None => "Stopped by workflow.".to_owned(),
            Some(other) => {
                return Err(NodeError::new(
                    "type_mismatch",
                    format!(
                        "Error message must be a string, got {}.",
                        value_type_name(other)
                    ),
                ));
            }
        };
        Err(NodeError::new("stopped", message))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(StopNode);
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::json;

    use super::*;

    fn item(value: Value) -> Item {
        Item::new(value.as_object().unwrap().clone())
    }

    #[tokio::test]
    async fn stops_with_non_retryable_custom_message() {
        let spec = NodeSpec::new("stop", "logic.stop")
            .with_params(json!({ "message": "Order {{ $json.id }} failed validation." }));
        let ctx = FakeContext::builder(spec)
            .descriptor(&DESCRIPTOR)
            .items(vec![item(json!({ "id": 42 }))])
            .build();
        let err = StopNode.execute(&ctx, PortMap::new()).await.unwrap_err();
        assert_eq!(err.code, "stopped");
        assert_eq!(err.message, "Order 42 failed validation.");
        assert!(!err.retryable);
    }

    #[tokio::test]
    async fn empty_input_and_missing_message_use_default() {
        let spec = NodeSpec::new("stop", "logic.stop").with_params(json!({}));
        let ctx = FakeContext::builder(spec).descriptor(&DESCRIPTOR).build();
        let err = StopNode.execute(&ctx, PortMap::new()).await.unwrap_err();
        assert_eq!(err.code, "stopped");
        assert_eq!(err.message, "Stopped by workflow.");
        assert!(!err.retryable);
    }

    #[tokio::test]
    async fn wrong_type_message_returns_non_retryable_error() {
        let spec = NodeSpec::new("stop", "logic.stop").with_params(json!({ "message": 123 }));
        let ctx = FakeContext::builder(spec).descriptor(&DESCRIPTOR).build();
        let err = StopNode.execute(&ctx, PortMap::new()).await.unwrap_err();
        assert_eq!(err.code, "type_mismatch");
        assert!(!err.retryable);
    }
}
