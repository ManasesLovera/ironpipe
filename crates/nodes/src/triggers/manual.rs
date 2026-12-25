//! The `trigger.manual` step.

use ironpipe_core::{
    Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, ParamIssue, PortMap,
    async_trait,
};
use serde_json::Value;

use super::{passthrough, trigger_descriptor};

struct ManualNode {
    descriptor: NodeDescriptor,
}

impl ManualNode {
    fn new() -> Self {
        Self {
            descriptor: trigger_descriptor(
                "trigger.manual",
                "Manual trigger",
                "Start a run by hand from the editor or the command line.",
                "play",
                Vec::new(),
            ),
        }
    }
}

#[async_trait]
impl Node for ManualNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, _params: &Value) -> Vec<ParamIssue> {
        Vec::new()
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
    registry.register(ManualNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::{Value, json};

    use super::*;

    #[tokio::test]
    async fn passes_input_items_through() {
        let node = ManualNode::new();
        let item = Item::new(match json!({"name": "Ana"}) {
            Value::Object(map) => map,
            _ => panic!("object"),
        });
        let ctx = FakeContext::builder(NodeSpec::new("start", "trigger.manual"))
            .descriptor(node.descriptor())
            .items(vec![item.clone()])
            .build();
        let mut input = PortMap::new();
        input.insert("main".into(), vec![item.clone()]);
        let NodeOutcome::Output(out) = node.execute(&ctx, input).await.expect("run") else {
            panic!("trigger does not suspend");
        };
        assert_eq!(out["main"], [item]);
        let NodeOutcome::Output(out) = node.execute(&ctx, PortMap::new()).await.expect("run")
        else {
            panic!("trigger does not suspend");
        };
        assert!(out["main"].is_empty());
    }

    #[test]
    fn has_no_inputs_or_params() {
        let node = ManualNode::new();
        assert!(node.descriptor().inputs.is_empty());
        assert!(node.descriptor().params.is_empty());
        assert!(node.descriptor().safe_to_repeat);
        assert_eq!(node.outputs(&json!({})), ["main"]);
        assert!(node.validate(&json!({})).is_empty());
        let mut registry = NodeRegistry::new();
        register(&mut registry);
    }
}
