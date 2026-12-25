//! The `logic.switch` step.

use std::{collections::HashSet, sync::LazyLock};

use ironpipe_core::{
    ERROR_PORT, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use crate::conditions::{evaluate_check, validate_conditions, value_type_name};

const FALLBACK_PORT: &str = "fallback";

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "logic.switch",
    version: 1,
    name: "Switch",
    description: "Routes items to named outputs based on ordered rules.",
    group: NodeGroup::Logic,
    icon: "split",
    inputs: vec![MAIN_PORT],
    params: vec![
        ParamField::new(
            "mode",
            "Send to",
            ParamKind::Select(vec![
                SelectOption {
                    value: "first",
                    label: "First matching rule",
                },
                SelectOption {
                    value: "all",
                    label: "All matching rules",
                },
            ]),
        )
        .default_value("first"),
        ParamField::new(
            "rules",
            "Rules",
            ParamKind::List(vec![
                ParamField::new("name", "Output name", ParamKind::Text)
                    .required()
                    .help(
                        "Unique output port name. Cannot be \"fallback\" or \"error\" \
                         or contain expressions.",
                    ),
                ParamField::new(
                    "check",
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
                    .show_when("check", vec![json!("conditions")]),
                ParamField::new("condition", "Expression", ParamKind::Text)
                    .required()
                    .expressions()
                    .help("An expression that returns true or false.")
                    .show_when("check", vec![json!("expression")]),
            ]),
        )
        .default_value(json!([])),
    ],
    safe_to_repeat: true,
});

struct SwitchNode;

fn is_valid_rule_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name != FALLBACK_PORT
        && name != ERROR_PORT
        && !name.contains("{{")
        && !name.contains("}}")
}

#[async_trait]
impl Node for SwitchNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("first");
        if !matches!(mode, "first" | "all") {
            issues.push(ParamIssue::new(
                "mode",
                format!("Invalid mode {mode:?}. Choose \"first\" or \"all\"."),
            ));
        }
        let Some(rules) = params.get("rules").and_then(Value::as_array) else {
            if params.get("rules").is_some() {
                issues.push(ParamIssue::new("rules", "Rules must be an array."));
            }
            return issues;
        };
        let mut seen = HashSet::new();
        for (i, rule) in rules.iter().enumerate() {
            let base = format!("rules[{i}]");
            let Some(obj) = rule.as_object() else {
                issues.push(ParamIssue::new(base, "Each rule must be an object."));
                continue;
            };
            match obj.get("name").and_then(Value::as_str) {
                None => issues.push(ParamIssue::new(
                    format!("{base}.name"),
                    "Enter an output name.",
                )),
                Some(name) if name.trim().is_empty() => issues.push(ParamIssue::new(
                    format!("{base}.name"),
                    "Output name cannot be empty.",
                )),
                Some(name) if name == FALLBACK_PORT || name == ERROR_PORT => {
                    issues.push(ParamIssue::new(
                        format!("{base}.name"),
                        format!("The output name {name:?} is reserved. Choose another name."),
                    ));
                }
                Some(name) if name.contains("{{") || name.contains("}}") => {
                    issues.push(ParamIssue::new(
                        format!("{base}.name"),
                        "Output names cannot contain expressions.",
                    ));
                }
                Some(name) if !seen.insert(name) => issues.push(ParamIssue::new(
                    format!("{base}.name"),
                    format!("The output name {name:?} is already used by another rule."),
                )),
                Some(_) => {}
            }
            let check = obj
                .get("check")
                .and_then(Value::as_str)
                .unwrap_or("conditions");
            if !matches!(check, "conditions" | "expression") {
                issues.push(ParamIssue::new(
                    format!("{base}.check"),
                    format!(
                        "Invalid check mode {check:?}. Choose \"conditions\" or \"expression\"."
                    ),
                ));
            }
            if check == "conditions"
                && let Some(conditions) = obj.get("conditions")
            {
                issues.extend(validate_conditions(
                    conditions,
                    &format!("{base}.conditions"),
                ));
            }
        }
        issues
    }

    fn outputs(&self, params: &Value) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        if let Some(rules) = params.get("rules").and_then(Value::as_array) {
            for rule in rules {
                if let Some(name) = rule.get("name").and_then(Value::as_str)
                    && is_valid_rule_name(name)
                    && seen.insert(name)
                {
                    out.push(name.to_owned());
                }
            }
        }
        out.push(FALLBACK_PORT.to_owned());
        out
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        mut input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let items = input.remove(MAIN_PORT).unwrap_or_default();
        let mut output: PortMap = self
            .outputs(&ctx.node().params)
            .into_iter()
            .map(|name| (name, Vec::new()))
            .collect();

        for (index, item) in items.into_iter().enumerate() {
            let resolved = ctx.params(index).await?;
            let params = resolved.as_object().ok_or_else(|| {
                NodeError::new(
                    "invalid_params",
                    format!(
                        "Switch parameters must be an object, got {}.",
                        value_type_name(&resolved)
                    ),
                )
            })?;
            let mode = params
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("first");
            let first_only = match mode {
                "first" => true,
                "all" => false,
                other => {
                    return Err(NodeError::new(
                        "invalid_params",
                        format!("Unknown Switch mode {other:?}. Use \"first\" or \"all\"."),
                    ));
                }
            };
            let rules = match params.get("rules") {
                Some(Value::Array(list)) => list.as_slice(),
                Some(other) => {
                    return Err(NodeError::new(
                        "invalid_params",
                        format!(
                            "Item {index}: rules must be an array, got {}.",
                            value_type_name(other)
                        ),
                    ));
                }
                None => &[],
            };

            let mut matched = false;
            for (rule_idx, rule) in rules.iter().enumerate() {
                let rule_obj = rule.as_object().ok_or_else(|| {
                    NodeError::new(
                        "invalid_params",
                        format!(
                            "Item {index}, rules[{rule_idx}]: expected an object, got {}.",
                            value_type_name(rule)
                        ),
                    )
                })?;
                let name = rule_obj
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        NodeError::new(
                            "invalid_params",
                            format!("Item {index}, rules[{rule_idx}].name must be a string."),
                        )
                    })?;
                if !is_valid_rule_name(name) {
                    return Err(NodeError::new(
                        "invalid_params",
                        format!("Invalid Switch output name {name:?}."),
                    ));
                }
                if evaluate_check(rule_obj, "check", index)? {
                    output
                        .entry(name.to_owned())
                        .or_default()
                        .push(item.clone());
                    matched = true;
                    if first_only {
                        break;
                    }
                }
            }

            if !matched {
                output
                    .entry(FALLBACK_PORT.to_owned())
                    .or_default()
                    .push(item);
            }
        }

        Ok(NodeOutcome::Output(output))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(SwitchNode);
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
        let spec = NodeSpec::new("sw", "logic.switch").with_params(params);
        let ctx = FakeContext::builder(spec)
            .descriptor(&DESCRIPTOR)
            .items(items.clone())
            .build();
        let input = PortMap::from([(MAIN_PORT.to_owned(), items)]);
        match SwitchNode.execute(&ctx, input).await? {
            NodeOutcome::Output(map) => Ok(map),
            NodeOutcome::Suspend(_) => panic!("unexpected suspend"),
        }
    }

    #[tokio::test]
    async fn first_match_and_fallback() {
        let params = json!({
            "mode": "first",
            "rules": [
                {
                    "name": "high",
                    "check": "conditions",
                    "conditions": { "match": "all", "conditions": [{ "left": "{{ $json.n }}", "operator": "greater", "right": 5 }] }
                },
                {
                    "name": "positive",
                    "check": "conditions",
                    "conditions": { "match": "all", "conditions": [{ "left": "{{ $json.n }}", "operator": "greater", "right": 0 }] }
                }
            ]
        });
        let out = run(
            params,
            vec![
                item(json!({ "n": 10 })),
                item(json!({ "n": 2 })),
                item(json!({ "n": -1 })),
            ],
        )
        .await
        .unwrap();
        assert_eq!(out["high"].len(), 1);
        assert_eq!(out["positive"].len(), 1);
        assert_eq!(out[FALLBACK_PORT].len(), 1);
    }

    #[tokio::test]
    async fn all_matches_sends_to_every_matching_rule() {
        let params = json!({
            "mode": "all",
            "rules": [
                {
                    "name": "high",
                    "check": "conditions",
                    "conditions": { "match": "all", "conditions": [{ "left": "{{ $json.n }}", "operator": "greater", "right": 5 }] }
                },
                {
                    "name": "positive",
                    "check": "conditions",
                    "conditions": { "match": "all", "conditions": [{ "left": "{{ $json.n }}", "operator": "greater", "right": 0 }] }
                }
            ]
        });
        let out = run(params, vec![item(json!({ "n": 10 }))]).await.unwrap();
        assert_eq!(out["high"].len(), 1);
        assert_eq!(out["positive"].len(), 1);
        assert!(out[FALLBACK_PORT].is_empty());
    }

    #[test]
    fn validate_rejects_colliding_reserved_and_expression_names() {
        let params = json!({
            "rules": [
                { "name": "dup" },
                { "name": "dup" },
                { "name": "fallback" },
                { "name": "error" },
                { "name": "{{ $json.branch }}" }
            ]
        });
        let issues = SwitchNode.validate(&params);
        assert_eq!(issues.len(), 4);
        assert_eq!(SwitchNode.outputs(&params), vec!["dup", "fallback"]);
    }

    #[tokio::test]
    async fn empty_input_and_wrong_type() {
        let out = run(json!({ "rules": [] }), vec![]).await.unwrap();
        assert!(out[FALLBACK_PORT].is_empty());

        let err = run(
            json!({
                "rules": [{
                    "name": "ok",
                    "check": "conditions",
                    "conditions": { "match": "all", "conditions": [{ "left": "{{ $json.n }}", "operator": "greater", "right": 1 }] }
                }]
            }),
            vec![item(json!({ "n": "10" }))],
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "type_mismatch");
    }
}
