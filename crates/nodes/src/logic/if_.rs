//! The `logic.if` step.

use std::sync::LazyLock;

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use crate::conditions::{evaluate_check, validate_conditions, value_type_name};

const TRUE_PORT: &str = "true";
const FALSE_PORT: &str = "false";

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "logic.if",
    version: 1,
    name: "If",
    description: "Splits items between true and false outputs based on a condition.",
    group: NodeGroup::Logic,
    icon: "git-branch",
    inputs: vec![MAIN_PORT],
    params: vec![
        ParamField::new(
            "mode",
            "Check",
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
        .default_value("conditions"),
        ParamField::new("conditions", "Conditions", ParamKind::Conditions)
            .expressions()
            .default_value(json!({ "match": "all", "conditions": [] }))
            .show_when("mode", vec![json!("conditions")]),
        ParamField::new("condition", "Expression", ParamKind::Text)
            .required()
            .expressions()
            .help("An expression that returns true or false, such as {{ $json.urgent }}.")
            .show_when("mode", vec![json!("expression")]),
    ],
    safe_to_repeat: true,
});

struct IfNode;

#[async_trait]
impl Node for IfNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("conditions");
        if !matches!(mode, "conditions" | "expression") {
            issues.push(ParamIssue::new(
                "mode",
                format!("Invalid mode {mode:?}. Choose \"conditions\" or \"expression\"."),
            ));
        }
        if mode == "conditions"
            && let Some(conditions) = params.get("conditions")
        {
            issues.extend(validate_conditions(conditions, "conditions"));
        }
        issues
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
            let resolved = ctx.params(index).await?;
            let params = resolved.as_object().ok_or_else(|| {
                NodeError::new(
                    "invalid_params",
                    format!(
                        "If parameters must be an object, got {}.",
                        value_type_name(&resolved)
                    ),
                )
            })?;
            if evaluate_check(params, "mode", index)? {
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
    registry.register(IfNode);
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::json;

    use super::*;

    fn item(value: Value) -> Item {
        Item::new(value.as_object().unwrap().clone())
    }

    async fn run(params: Value, items: Vec<Item>) -> Result<PortMap, NodeError> {
        let spec = NodeSpec::new("i", "logic.if").with_params(params);
        let ctx = FakeContext::builder(spec)
            .descriptor(&DESCRIPTOR)
            .items(items.clone())
            .build();
        let input = PortMap::from([(MAIN_PORT.to_owned(), items)]);
        match IfNode.execute(&ctx, input).await? {
            NodeOutcome::Output(map) => Ok(map),
            NodeOutcome::Suspend(_) => panic!("unexpected suspend"),
        }
    }

    #[tokio::test]
    async fn routes_items_to_true_and_false_ports() {
        let out = run(
            json!({
                "mode": "conditions",
                "conditions": {
                    "match": "all",
                    "conditions": [{ "left": "{{ $json.age }}", "operator": "greater_or_equal", "right": 18 }]
                }
            }),
            vec![
                item(json!({ "age": 21 })),
                item(json!({ "age": 12 })),
            ],
        )
        .await
        .unwrap();
        assert_eq!(out[TRUE_PORT].len(), 1);
        assert_eq!(out[FALSE_PORT].len(), 1);
    }

    #[tokio::test]
    async fn empty_input_returns_empty_branches() {
        let out = run(json!({ "mode": "conditions" }), vec![]).await.unwrap();
        assert!(out[TRUE_PORT].is_empty());
        assert!(out[FALSE_PORT].is_empty());
    }

    #[tokio::test]
    async fn missing_field_routes_to_false_for_exists() {
        let out = run(
            json!({
                "mode": "conditions",
                "conditions": {
                    "match": "all",
                    "conditions": [{ "left": "{{ $json.email }}", "operator": "is_not_empty" }]
                }
            }),
            vec![item(json!({}))],
        )
        .await
        .unwrap();
        assert!(out[TRUE_PORT].is_empty());
        assert_eq!(out[FALSE_PORT].len(), 1);
    }

    #[tokio::test]
    async fn wrong_type_returns_error() {
        let err = run(
            json!({
                "mode": "conditions",
                "conditions": {
                    "match": "all",
                    "conditions": [{ "left": "{{ $json.age }}", "operator": "greater", "right": 18 }]
                }
            }),
            vec![item(json!({ "age": "21" }))],
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "type_mismatch");
    }
}
