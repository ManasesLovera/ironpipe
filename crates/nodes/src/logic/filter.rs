//! The `logic.filter` step.

use std::sync::LazyLock;

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use crate::conditions::{evaluate_check, validate_conditions, value_type_name};

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "logic.filter",
    version: 1,
    name: "Filter",
    description: "Keeps only the items that match a condition.",
    group: NodeGroup::Logic,
    icon: "filter",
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
            .help("An expression that returns true or false, such as {{ $json.active }}.")
            .show_when("mode", vec![json!("expression")]),
    ],
    safe_to_repeat: true,
});

struct FilterNode;

#[async_trait]
impl Node for FilterNode {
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
            let resolved = ctx.params(index).await?;
            let params = resolved.as_object().ok_or_else(|| {
                NodeError::new(
                    "invalid_params",
                    format!(
                        "Filter parameters must be an object, got {}.",
                        value_type_name(&resolved)
                    ),
                )
            })?;
            if evaluate_check(params, "mode", index)? {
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
    registry.register(FilterNode);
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
        let spec = NodeSpec::new("f", "logic.filter").with_params(params);
        let ctx = FakeContext::builder(spec)
            .descriptor(&DESCRIPTOR)
            .items(items.clone())
            .build();
        let input = PortMap::from([(MAIN_PORT.to_owned(), items)]);
        match FilterNode.execute(&ctx, input).await? {
            NodeOutcome::Output(map) => Ok(map),
            NodeOutcome::Suspend(_) => panic!("unexpected suspend"),
        }
    }

    #[tokio::test]
    async fn filters_with_conditions_all_and_any() {
        let items = vec![
            item(json!({ "role": "admin", "score": 90 })),
            item(json!({ "role": "user", "score": 95 })),
            item(json!({ "role": "user", "score": 10 })),
        ];
        let out = run(
            json!({
                "mode": "conditions",
                "conditions": {
                    "match": "any",
                    "conditions": [
                        { "left": "{{ $json.role }}", "operator": "equals", "right": "admin" },
                        { "left": "{{ $json.score }}", "operator": "greater", "right": 50 }
                    ]
                }
            }),
            items,
        )
        .await
        .unwrap();
        assert_eq!(out[MAIN_PORT].len(), 2);
    }

    #[tokio::test]
    async fn filters_with_expression_and_rejects_non_bool() {
        let out = run(
            json!({ "mode": "expression", "condition": "{{ $json.active }}" }),
            vec![
                item(json!({ "active": true })),
                item(json!({ "active": false })),
            ],
        )
        .await
        .unwrap();
        assert_eq!(out[MAIN_PORT].len(), 1);

        let err = run(
            json!({ "mode": "expression", "condition": "{{ $json.active }}" }),
            vec![item(json!({ "active": "yes" }))],
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "type_mismatch");
    }

    #[tokio::test]
    async fn empty_and_missing_field_inputs() {
        let out = run(json!({ "mode": "conditions" }), vec![]).await.unwrap();
        assert!(out[MAIN_PORT].is_empty());

        let out = run(
            json!({
                "mode": "conditions",
                "conditions": {
                    "match": "all",
                    "conditions": [{ "left": "{{ $json.missing }}", "operator": "exists" }]
                }
            }),
            vec![item(json!({}))],
        )
        .await
        .unwrap();
        assert!(out[MAIN_PORT].is_empty());
    }
}
