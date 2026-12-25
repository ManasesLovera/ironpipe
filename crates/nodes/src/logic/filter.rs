//! The `logic.filter` step.

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamIssue, PortMap, async_trait,
};
use serde_json::Value;

use crate::conditions;

struct FilterNode {
    descriptor: NodeDescriptor,
}

impl FilterNode {
    fn new() -> Self {
        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.filter",
                version: 1,
                name: "Filter",
                description: "Keep only the items that match a condition.",
                group: NodeGroup::Logic,
                icon: "filter",
                inputs: vec![MAIN_PORT],
                params: conditions::condition_fields(),
                safe_to_repeat: true,
            },
        }
    }
}

#[async_trait]
impl Node for FilterNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        conditions::validate_condition_params(params, "", &mut issues);
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![MAIN_PORT.into()]
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let mut kept = Vec::new();
        for (index, item) in input.into_values().flatten().enumerate() {
            let params = ctx.params(index).await?;
            let keep = conditions::evaluate_condition_params(&params)
                .map_err(|error| error.into_node_error(index))?;
            if keep {
                kept.push(item);
            }
        }
        let mut output = PortMap::new();
        output.insert(MAIN_PORT.into(), kept);
        Ok(NodeOutcome::Output(output))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(FilterNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::{Value, json};

    use super::*;

    fn node() -> FilterNode {
        FilterNode::new()
    }

    fn spec(params: Value) -> NodeSpec {
        NodeSpec::new("filter", "logic.filter").with_params(params)
    }

    fn item(value: Value) -> Item {
        match value {
            Value::Object(map) => Item::new(map),
            _ => panic!("item must be an object"),
        }
    }

    async fn run(node: &FilterNode, params: Value, items: Vec<Item>) -> Result<PortMap, NodeError> {
        let ctx = FakeContext::builder(spec(params))
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        let mut input = PortMap::new();
        input.insert(MAIN_PORT.into(), items);
        match node.execute(&ctx, input).await? {
            NodeOutcome::Output(out) => Ok(out),
            NodeOutcome::Suspend(_) => panic!("filter does not suspend"),
        }
    }

    #[tokio::test]
    async fn keeps_matching_items() {
        let node = node();
        let params = json!({
            "mode": "conditions",
            "conditions": {
                "match": "any",
                "conditions": [
                    {"left": "{{ $json.kind }}", "operator": "equals", "right": "order"},
                    {"left": "{{ $json.total }}", "operator": "greater_or_equal", "right": 100}
                ]
            }
        });
        let items = vec![
            item(json!({"kind": "order", "total": 10})),
            item(json!({"kind": "refund", "total": 100})),
            item(json!({"kind": "note", "total": 1})),
        ];
        let out = run(&node, params, items).await.expect("run");
        assert_eq!(out[MAIN_PORT].len(), 2);
        assert_eq!(out[MAIN_PORT][0].json["kind"], json!("order"));
        assert_eq!(out[MAIN_PORT][1].json["total"], json!(100));
    }

    #[tokio::test]
    async fn keeps_nothing_when_no_item_matches() {
        let node = node();
        let params = json!({
            "mode": "conditions",
            "conditions": {
                "match": "all",
                "conditions": [{"left": "{{ $json.v }}", "operator": "greater", "right": 5}]
            }
        });
        let out = run(&node, params, vec![item(json!({"v": 1}))])
            .await
            .expect("run");
        assert!(out[MAIN_PORT].is_empty());
    }

    #[tokio::test]
    async fn handles_empty_input() {
        let node = node();
        let out = run(&node, json!({"condition": "{{ true }}"}), Vec::new())
            .await
            .expect("run");
        assert!(out[MAIN_PORT].is_empty());
    }

    #[tokio::test]
    async fn missing_field_and_wrong_type_fail_with_fix() {
        let node = node();
        let params = json!({
            "mode": "conditions",
            "conditions": {
                "match": "all",
                "conditions": [{"left": "{{ $json.count }}", "operator": "less", "right": 3}]
            }
        });
        let error = run(&node, params, vec![item(json!({}))]).await.unwrap_err();
        assert!(error.message.contains("missing (null)"));
        let node = self::node();
        let params = json!({
            "mode": "conditions",
            "conditions": {
                "match": "all",
                "conditions": [{"left": "{{ $json.count }}", "operator": "less", "right": 3}]
            }
        });
        let error = run(&node, params, vec![item(json!({"count": "2"}))])
            .await
            .unwrap_err();
        assert!(error.message.contains("compares numbers"));
        let error = run(
            &node,
            json!({"condition": "{{ $json.has }}" }),
            vec![item(json!({"has": "yes"}))],
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("instead of true or false"));
    }

    #[test]
    fn validation_and_outputs() {
        let node = node();
        assert_eq!(node.outputs(&json!({})), [MAIN_PORT]);
        let issues = node.validate(&json!({
            "mode": "conditions",
            "conditions": {"match": "any", "conditions": []}
        }));
        assert_eq!(issues.len(), 1);
        let issues = node.validate(&json!({
            "mode": "conditions",
            "conditions": {
                "match": "any",
                "conditions": [{"left": 1, "operator": "like", "right": 1}]
            }
        }));
        assert!(issues[0].message.contains("Unknown operator"));
        let mut registry = NodeRegistry::new();
        register(&mut registry);
    }
}
