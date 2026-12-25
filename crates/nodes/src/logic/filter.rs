//! The `logic.filter` step.

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use crate::conditions::{evaluate_step_params, validate_conditions};

struct FilterNode {
    descriptor: NodeDescriptor,
}

impl FilterNode {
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
            .help("An expression that returns true or false, such as {{ $json.total > 100 }}.")
            .show_when("mode", vec![json!("expression")]);

        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.filter",
                version: 1,
                name: "Filter",
                description: "Keeps only the items that match the conditions or expression.",
                group: NodeGroup::Logic,
                icon: "filter",
                inputs: vec![MAIN_PORT],
                params: vec![mode, conditions, expression],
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
        vec![MAIN_PORT.to_owned()]
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        mut input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let items = input.remove(MAIN_PORT).unwrap_or_default();
        let mut kept = Vec::new();
        for (index, item) in items.into_iter().enumerate() {
            let params = ctx.params(index).await?;
            if evaluate_step_params(&params)? {
                kept.push(item);
            }
        }
        Ok(NodeOutcome::Output(PortMap::from([(
            MAIN_PORT.to_owned(),
            kept,
        )])))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(FilterNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{
        Item, NodeSpec,
        testkit::{FakeContext, FakeScriptEngine},
    };

    use super::*;

    fn item(v: Value) -> Item {
        Item::new(v.as_object().unwrap().clone())
    }

    #[test]
    fn descriptor_snapshot() {
        let node = FilterNode::new();
        insta::assert_json_snapshot!("filter_descriptor", node.descriptor());
    }

    #[tokio::test]
    async fn filters_with_conditions() {
        let node = FilterNode::new();
        let items = vec![
            item(json!({ "age": 15 })),
            item(json!({ "age": 25 })),
            item(json!({ "age": 30 })),
        ];
        let spec = NodeSpec::new("f", "logic.filter").with_params(json!({
            "mode": "conditions",
            "conditions": {
                "match": "all",
                "conditions": [{ "left": "{{ $json.age }}", "operator": "greater_or_equal", "right": 18 }]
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
        assert_eq!(ports[MAIN_PORT].len(), 2);
        assert_eq!(ports[MAIN_PORT][0].json["age"], json!(25));
    }

    #[tokio::test]
    async fn filters_with_expression_and_rejects_non_bool() {
        let node = FilterNode::new();
        let items = vec![item(json!({ "ok": true }))];

        let spec = NodeSpec::new("f", "logic.filter").with_params(json!({
            "mode": "expression",
            "expression": "{{ $json.ok }}"
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        let NodeOutcome::Output(ports) = node
            .execute(&ctx, PortMap::from([(MAIN_PORT.to_owned(), items.clone())]))
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(ports[MAIN_PORT].len(), 1);

        let bad_spec = NodeSpec::new("f", "logic.filter").with_params(json!({
            "mode": "expression",
            "expression": "{{ expr }}"
        }));
        let ctx = FakeContext::builder(bad_spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .script_engine(FakeScriptEngine::new().with_value("expr", json!("yes")))
            .build();
        let err = node
            .execute(&ctx, PortMap::from([(MAIN_PORT.to_owned(), items)]))
            .await
            .unwrap_err();
        assert_eq!(err.code, "type_mismatch");
    }

    #[tokio::test]
    async fn empty_input_and_missing_field_error() {
        let node = FilterNode::new();
        let ctx = FakeContext::builder(NodeSpec::new("f", "logic.filter"))
            .descriptor(node.descriptor())
            .build();
        assert_eq!(
            node.execute(&ctx, PortMap::new()).await.unwrap(),
            NodeOutcome::Output(PortMap::from([(MAIN_PORT.to_owned(), Vec::new())]))
        );

        let items = vec![item(json!({}))];
        let spec = NodeSpec::new("f", "logic.filter").with_params(json!({
            "mode": "conditions",
            "conditions": {
                "match": "all",
                "conditions": [{ "left": "{{ $json.score }}", "operator": "greater", "right": 10 }]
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
