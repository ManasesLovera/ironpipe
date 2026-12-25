//! The `logic.stop` step.

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamField, ParamKind, PortMap, async_trait,
};
use serde_json::Value;

struct StopNode {
    descriptor: NodeDescriptor,
}

impl StopNode {
    fn new() -> Self {
        let message = ParamField::new("message", "Error message", ParamKind::Text)
            .required()
            .expressions()
            .once()
            .help("Error message shown when the workflow stops here.");

        let code = ParamField::new("code", "Error code", ParamKind::Text)
            .default_value("stopped")
            .help("Optional machine-readable error code.");

        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.stop",
                version: 1,
                name: "Stop with error",
                description: "Stops the workflow with a custom error that is not retried.",
                group: NodeGroup::Logic,
                icon: "octagon-x",
                inputs: vec![MAIN_PORT],
                params: vec![message, code],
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

    fn outputs(&self, _params: &Value) -> Vec<String> {
        Vec::new()
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        _input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let params = ctx.params(0).await?;
        let message = text_param(&params, "message", "Error message")?
            .unwrap_or_else(|| "Workflow stopped by a Stop with error step.".to_owned());
        let code =
            text_param(&params, "code", "Error code")?.unwrap_or_else(|| "stopped".to_owned());
        // NodeError::new always sets retryable = false.
        Err(NodeError::new(code, message))
    }
}

fn value_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// Returns trimmed non-empty text, None for absent/null/blank, or a type error.
fn text_param(params: &Value, key: &str, label: &str) -> Result<Option<String>, NodeError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_owned()))
            }
        }
        Some(other) => Err(NodeError::new(
            "type_mismatch",
            format!(
                "{label} must be text, not {}. Wrap it in an expression such as {{{{ \"{} \" + {} }}}}.",
                value_kind(other),
                key,
                key
            ),
        )),
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(StopNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::json;

    use super::*;

    #[test]
    fn descriptor_snapshot() {
        let node = StopNode::new();
        insta::assert_json_snapshot!("stop_descriptor", node.descriptor());
    }

    #[tokio::test]
    async fn stops_with_custom_non_retryable_error() {
        let node = StopNode::new();
        let items = vec![Item::new(
            json!({ "reason": "missing invoice" })
                .as_object()
                .unwrap()
                .clone(),
        )];
        let spec = NodeSpec::new("stop", "logic.stop").with_params(json!({
            "message": "Stopped: {{ $json.reason }}",
            "code": "missing_data"
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items)
            .build();
        let err = node.execute(&ctx, PortMap::new()).await.unwrap_err();
        assert_eq!(err.code, "missing_data");
        assert_eq!(err.message, "Stopped: missing invoice");
        assert!(!err.retryable);
        assert!(node.outputs(&json!({})).is_empty());
    }

    #[tokio::test]
    async fn wrong_type_message_is_reported() {
        let node = StopNode::new();
        let items = vec![Item::new(
            json!({ "count": 3 }).as_object().unwrap().clone(),
        )];
        let spec = NodeSpec::new("stop", "logic.stop").with_params(json!({
            "message": "{{ $json.count }}"
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items)
            .build();
        let err = node.execute(&ctx, PortMap::new()).await.unwrap_err();
        assert_eq!(err.code, "type_mismatch");
        assert!(err.message.contains("Error message"));
    }

    #[tokio::test]
    async fn empty_params_uses_default_error() {
        let node = StopNode::new();
        let ctx = FakeContext::builder(NodeSpec::new("stop", "logic.stop"))
            .descriptor(node.descriptor())
            .build();
        let err = node.execute(&ctx, PortMap::new()).await.unwrap_err();
        assert_eq!(err.code, "stopped");
        assert!(!err.retryable);
        assert!(!err.message.is_empty());
    }
}
