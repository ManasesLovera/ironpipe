//! The `logic.if` step.

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamIssue, PortMap, async_trait,
};
use serde_json::Value;

use crate::conditions;

struct IfNode {
    descriptor: NodeDescriptor,
}

impl IfNode {
    fn new() -> Self {
        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.if",
                version: 1,
                name: "If",
                description: "Send each item to one of two outputs based on a condition.",
                group: NodeGroup::Logic,
                icon: "git-branch",
                inputs: vec![MAIN_PORT],
                params: conditions::condition_fields(),
                safe_to_repeat: true,
            },
        }
    }
}

#[async_trait]
impl Node for IfNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        conditions::validate_condition_params(params, "", &mut issues);
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec!["true".into(), "false".into()]
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let mut yes = Vec::new();
        let mut no = Vec::new();
        for (index, item) in input.into_values().flatten().enumerate() {
            let params = ctx.params(index).await?;
            let result = conditions::evaluate_condition_params(&params)
                .map_err(|error| error.into_node_error(index))?;
            if result {
                yes.push(item);
            } else {
                no.push(item);
            }
        }
        let mut output = PortMap::new();
        output.insert("true".into(), yes);
        output.insert("false".into(), no);
        Ok(NodeOutcome::Output(output))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(IfNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::json;

    use super::*;

    fn node() -> IfNode {
        IfNode::new()
    }

    fn spec(params: Value) -> NodeSpec {
        NodeSpec::new("check", "logic.if").with_params(params)
    }

    fn item(value: Value) -> Item {
        let Value::Object(map) = value else {
            panic!("item must be an object");
        };
        Item::new(map)
    }

    async fn run(params: Value, items: Vec<Item>) -> Result<PortMap, NodeError> {
        let node = node();
        let spec = spec(params);
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        let mut input = PortMap::new();
        input.insert(MAIN_PORT.into(), items);
        match node.execute(&ctx, input).await? {
            NodeOutcome::Output(out) => Ok(out),
            NodeOutcome::Suspend(_) => panic!("if does not suspend"),
        }
    }

    #[tokio::test]
    async fn routes_by_expression() {
        let params = json!({"condition": "{{ $json.urgent }}"});
        let ctx_params = params.clone();
        let out = run_with_expression(ctx_params).await;
        assert_eq!(out["true"].len(), 1);
        assert_eq!(out["false"].len(), 1);
        assert_eq!(out["true"][0].json.get("id"), Some(&json!(1)));
        assert_eq!(out["false"][0].json.get("id"), Some(&json!(2)));
    }

    async fn run_with_expression(params: Value) -> PortMap {
        let node = node();
        let items = vec![
            item(json!({"id": 1, "urgent": true})),
            item(json!({"id": 2, "urgent": false})),
        ];
        let ctx = FakeContext::builder(spec(params))
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        let mut input = PortMap::new();
        input.insert(MAIN_PORT.into(), items);
        match node.execute(&ctx, input).await.expect("run") {
            NodeOutcome::Output(out) => out,
            NodeOutcome::Suspend(_) => panic!("if does not suspend"),
        }
    }

    #[tokio::test]
    async fn routes_by_conditions() {
        let params = json!({
            "mode": "conditions",
            "conditions": {
                "match": "all",
                "conditions": [
                    {"left": "{{ $json.name }}", "operator": "starts_with", "right": "A"}
                ]
            }
        });
        let items = vec![item(json!({"name": "Alice"})), item(json!({"name": "Bob"}))];
        let out = run(params, items).await.expect("run");
        assert_eq!(out["true"].len(), 1);
        assert_eq!(out["false"].len(), 1);
    }

    #[tokio::test]
    async fn handles_empty_input() {
        let out = run(json!({"condition": "{{ true }}"}), Vec::new())
            .await
            .expect("run");
        assert!(out["true"].is_empty());
        assert!(out["false"].is_empty());
    }

    #[tokio::test]
    async fn wrong_types_and_missing_fields_fail_with_fix() {
        let params = json!({
            "mode": "conditions",
            "conditions": {
                "match": "all",
                "conditions": [{"left": "{{ $json.count }}", "operator": "greater", "right": 3}]
            }
        });
        let error = run(params.clone(), vec![item(json!({"count": "5"}))])
            .await
            .unwrap_err();
        assert_eq!(error.code, "condition_error");
        assert!(error.message.contains("compares numbers"));
        assert!(error.message.contains("Number(...)"));
        let error = run(params, vec![item(json!({}))]).await.unwrap_err();
        assert!(error.message.contains("missing (null)"));
        let error = run(
            json!({"condition": "{{ $json.missing }}"}),
            vec![item(json!({}))],
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("returned nothing"));
        assert!(error.message.contains("true or false"));
    }

    #[tokio::test]
    async fn validates_conditions_and_reports_issues() {
        let issues = node().validate(&json!({
            "mode": "conditions",
            "conditions": {"match": "all", "conditions": []}
        }));
        assert_eq!(issues.len(), 1);
        assert!(issues[0].path.ends_with("conditions"));
        let issues = node().validate(&json!({"condition": 5}));
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "condition");
        assert!(
            node()
                .validate(&json!({"condition": "{{ $json.ok }}"}))
                .is_empty()
        );
        let mut registry = NodeRegistry::new();
        register(&mut registry);
        assert_eq!(node().outputs(&json!({})), ["true", "false"]);
    }
}
