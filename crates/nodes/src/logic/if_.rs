//! The `logic.if` step.

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use crate::conditions::{evaluate_step_params, validate_conditions};

const TRUE_PORT: &str = "true";
const FALSE_PORT: &str = "false";

struct IfNode {
    descriptor: NodeDescriptor,
}

impl IfNode {
    fn new() -> Self {
        let mode = ParamField::new(
            "mode",
            "Match using",
            ParamKind::Select(vec![
                SelectOption {
                    value: "conditions",
                    label: "Conditions",
                },
                SelectOption {
                    value: "expression",
                    label: "Expression",
                },
            ]),
        )
        .required()
        .default_value("conditions");

        let conditions = ParamField::new("conditions", "Conditions", ParamKind::Conditions)
            .required()
            .default_value(json!({ "match": "all", "conditions": [] }))
            .expressions()
            .show_when("mode", vec![json!("conditions")]);

        let expression = ParamField::new("expression", "Expression", ParamKind::Text)
            .required()
            .expressions()
            .help("An expression that returns true or false, such as {{ $json.urgent }}.")
            .show_when("mode", vec![json!("expression")]);

        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.if",
                version: 1,
                name: "If",
                description: "Sends each item to true or false based on conditions or an expression.",
                group: NodeGroup::Logic,
                icon: "git-branch",
                inputs: vec![MAIN_PORT],
                params: vec![mode, conditions, expression],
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
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("conditions");
        match mode {
            "conditions" => params
                .get("conditions")
                .map(|c| validate_conditions(c, "conditions"))
                .unwrap_or_default(),
            "expression" => Vec::new(),
            other => vec![ParamIssue::new(
                "mode",
                format!("Unknown mode {other:?}. Use \"conditions\" or \"expression\"."),
            )],
        }
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![TRUE_PORT.to_owned(), FALSE_PORT.to_owned()]
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        mut input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let items = input.remove(MAIN_PORT).unwrap_or_default();
        let mut yes = Vec::new();
        let mut no = Vec::new();
        for (index, item) in items.into_iter().enumerate() {
            let params = ctx.params(index).await?;
            if evaluate_step_params(&params)? {
                yes.push(item);
            } else {
                no.push(item);
            }
        }
        Ok(NodeOutcome::Output(PortMap::from([
            (TRUE_PORT.to_owned(), yes),
            (FALSE_PORT.to_owned(), no),
        ])))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(IfNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};

    use super::*;

    fn item(v: Value) -> Item {
        Item::new(v.as_object().unwrap().clone())
    }

    #[test]
    fn descriptor_snapshot() {
        let node = IfNode::new();
        insta::assert_json_snapshot!("if_descriptor", node.descriptor());
    }

    #[tokio::test]
    async fn splits_true_and_false() {
        let node = IfNode::new();
        let items = vec![
            item(json!({ "status": "open" })),
            item(json!({ "status": "closed" })),
            item(json!({})),
        ];
        let spec = NodeSpec::new("i", "logic.if").with_params(json!({
            "mode": "conditions",
            "conditions": {
                "match": "all",
                "conditions": [{ "left": "{{ $json.status }}", "operator": "equals", "right": "open" }]
            }
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        let NodeOutcome::Output(ports) = node
            .execute(&ctx, PortMap::from([(MAIN_PORT.to_owned(), items)]))
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(ports[TRUE_PORT].len(), 1);
        assert_eq!(ports[FALSE_PORT].len(), 2);
    }

    #[tokio::test]
    async fn empty_input_returns_both_ports_empty() {
        let node = IfNode::new();
        let ctx = FakeContext::builder(NodeSpec::new("i", "logic.if"))
            .descriptor(node.descriptor())
            .build();
        let NodeOutcome::Output(ports) = node.execute(&ctx, PortMap::new()).await.unwrap() else {
            panic!()
        };
        assert!(ports[TRUE_PORT].is_empty());
        assert!(ports[FALSE_PORT].is_empty());
    }

    #[tokio::test]
    async fn wrong_type_returns_error() {
        let node = IfNode::new();
        let items = vec![item(json!({ "n": "10" }))];
        let spec = NodeSpec::new("i", "logic.if").with_params(json!({
            "mode": "conditions",
            "conditions": {
                "match": "all",
                "conditions": [{ "left": "{{ $json.n }}", "operator": "greater", "right": 5 }]
            }
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        assert_eq!(
            node.execute(&ctx, PortMap::from([(MAIN_PORT.to_owned(), items)]))
                .await
                .unwrap_err()
                .code,
            "type_mismatch"
        );
    }
}
