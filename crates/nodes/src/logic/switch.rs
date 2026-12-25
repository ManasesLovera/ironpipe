//! The `logic.switch` step.

use std::collections::HashSet;

use ironpipe_core::{
    ERROR_PORT, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use crate::conditions::{evaluate_conditions, validate_conditions};

const FALLBACK_PORT: &str = "fallback";

struct SwitchNode {
    descriptor: NodeDescriptor,
}

impl SwitchNode {
    fn new() -> Self {
        let match_mode = ParamField::new(
            "match_mode",
            "Rule matching",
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
        .required()
        .default_value("first");

        let rules = ParamField::new(
            "rules",
            "Rules",
            ParamKind::List(vec![
                ParamField::new("name", "Output name", ParamKind::Text)
                    .required()
                    .help("Unique output name. Cannot be \"fallback\", \"error\", or contain expressions."),
                ParamField::new("conditions", "Conditions", ParamKind::Conditions)
                    .required()
                    .default_value(json!({ "match": "all", "conditions": [] }))
                    .expressions(),
            ]),
        )
        .default_value(json!([]));

        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.switch",
                version: 1,
                name: "Switch",
                description: "Routes each item to named outputs using ordered rules, with a fallback.",
                group: NodeGroup::Logic,
                icon: "git-fork",
                inputs: vec![MAIN_PORT],
                params: vec![match_mode, rules],
                safe_to_repeat: true,
            },
        }
    }
}

fn is_valid_output_name(name: &str) -> Result<&str, &'static str> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Enter an output name for this rule.");
    }
    if trimmed.contains("{{") || trimmed.contains("}}") {
        return Err("Output names cannot contain expressions.");
    }
    if trimmed == FALLBACK_PORT || trimmed == ERROR_PORT {
        return Err("Output name cannot be \"fallback\" or \"error\".");
    }
    Ok(trimmed)
}

#[async_trait]
impl Node for SwitchNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        if let Some(mode) = params.get("match_mode").and_then(Value::as_str)
            && !matches!(mode, "first" | "all")
        {
            issues.push(ParamIssue::new(
                "match_mode",
                format!("Unknown match_mode {mode:?}. Use \"first\" or \"all\"."),
            ));
        }

        let Some(rules) = params.get("rules").and_then(Value::as_array) else {
            return issues;
        };

        let mut seen = HashSet::new();
        for (i, rule) in rules.iter().enumerate() {
            let path = format!("rules[{i}]");
            let name_raw = rule.get("name").and_then(Value::as_str).unwrap_or("");
            match is_valid_output_name(name_raw) {
                Ok(name) => {
                    if !seen.insert(name.to_owned()) {
                        issues.push(ParamIssue::new(
                            format!("{path}.name"),
                            format!("The output name {name:?} is used twice."),
                        ));
                    }
                }
                Err(msg) => issues.push(ParamIssue::new(format!("{path}.name"), msg)),
            }
            if let Some(conditions) = rule.get("conditions") {
                issues.extend(validate_conditions(
                    conditions,
                    &format!("{path}.conditions"),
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
                if let Some(raw) = rule.get("name").and_then(Value::as_str)
                    && let Ok(name) = is_valid_output_name(raw)
                    && seen.insert(name.to_owned())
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
        if let Some(rules) = ctx.node().params.get("rules").and_then(Value::as_array) {
            let mut seen = HashSet::new();
            for rule in rules {
                let raw_name = rule.get("name").and_then(Value::as_str).unwrap_or("");
                let name = is_valid_output_name(raw_name)
                    .map_err(|msg| NodeError::new("invalid_output_name", msg))?;
                if !seen.insert(name.to_owned()) {
                    return Err(NodeError::new(
                        "duplicate_output_name",
                        format!(
                            "The output name {name:?} is used twice. Give each rule a unique name."
                        ),
                    ));
                }
            }
        }
        let mut ports = PortMap::new();
        for name in self.outputs(&ctx.node().params) {
            ports.insert(name, Vec::new());
        }

        for (index, item) in items.into_iter().enumerate() {
            let params = ctx.params(index).await?;
            let match_all = match params
                .get("match_mode")
                .and_then(Value::as_str)
                .unwrap_or("first")
            {
                "first" => false,
                "all" => true,
                other => {
                    return Err(NodeError::new(
                        "invalid_mode",
                        format!("Unknown match_mode {other:?}. Use \"first\" or \"all\"."),
                    ));
                }
            };

            let rules = params
                .get("rules")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);

            let mut matched_any = false;
            let mut seen = HashSet::new();
            for rule in rules {
                let raw_name = rule.get("name").and_then(Value::as_str).unwrap_or("");
                let name = is_valid_output_name(raw_name)
                    .map_err(|msg| NodeError::new("invalid_output_name", msg))?;
                if !seen.insert(name.to_owned()) {
                    return Err(NodeError::new(
                        "duplicate_output_name",
                        format!(
                            "The output name {name:?} is used twice. Give each rule a unique name."
                        ),
                    ));
                }
                let conditions = rule.get("conditions").unwrap_or(&Value::Null);
                if evaluate_conditions(conditions)? {
                    ports.entry(name.to_owned()).or_default().push(item.clone());
                    matched_any = true;
                    if !match_all {
                        break;
                    }
                }
            }
            if !matched_any {
                ports
                    .entry(FALLBACK_PORT.to_owned())
                    .or_default()
                    .push(item);
            }
        }

        Ok(NodeOutcome::Output(ports))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(SwitchNode::new());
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
        let node = SwitchNode::new();
        insta::assert_json_snapshot!("switch_descriptor", node.descriptor());
    }

    #[test]
    fn outputs_and_validation_reject_collisions_and_expressions() {
        let node = SwitchNode::new();
        let params = json!({
            "rules": [
                { "name": "vip", "conditions": { "match": "all", "conditions": [] } },
                { "name": "vip", "conditions": { "match": "all", "conditions": [] } },
                { "name": "{{ $json.route }}", "conditions": { "match": "all", "conditions": [] } },
                { "name": "fallback", "conditions": { "match": "all", "conditions": [] } },
                { "name": "error", "conditions": { "match": "all", "conditions": [] } },
                { "name": "standard", "conditions": { "match": "all", "conditions": [] } }
            ]
        });
        assert_eq!(node.outputs(&params), vec!["vip", "standard", "fallback"]);
        let issues = node.validate(&params);
        assert_eq!(issues.len(), 4);
    }

    #[tokio::test]
    async fn first_and_all_match_modes() {
        let node = SwitchNode::new();
        let items = vec![
            item(json!({ "score": 95 })),
            item(json!({ "score": 50 })),
            item(json!({ "score": 10 })),
        ];
        let rules = json!([
            {
                "name": "high",
                "conditions": { "match": "all", "conditions": [{ "left": "{{ $json.score }}", "operator": "greater_or_equal", "right": 80 }] }
            },
            {
                "name": "passing",
                "conditions": { "match": "all", "conditions": [{ "left": "{{ $json.score }}", "operator": "greater_or_equal", "right": 40 }] }
            }
        ]);

        let first_spec = NodeSpec::new("sw", "logic.switch")
            .with_params(json!({ "match_mode": "first", "rules": rules }));
        let ctx = FakeContext::builder(first_spec)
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
        assert_eq!(ports["high"].len(), 1);
        assert_eq!(ports["passing"].len(), 1);
        assert_eq!(ports[FALLBACK_PORT].len(), 1);

        let all_spec = NodeSpec::new("sw", "logic.switch")
            .with_params(json!({ "match_mode": "all", "rules": rules }));
        let ctx = FakeContext::builder(all_spec)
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
        assert_eq!(ports["high"].len(), 1);
        assert_eq!(ports["passing"].len(), 2);
        assert_eq!(ports[FALLBACK_PORT].len(), 1);
    }

    #[tokio::test]
    async fn missing_field_and_wrong_type_are_reported() {
        let node = SwitchNode::new();
        let rules = json!([
            {
                "name": "high",
                "conditions": { "match": "all", "conditions": [{ "left": "{{ $json.score }}", "operator": "greater_or_equal", "right": 80 }] }
            }
        ]);

        // Missing field resolves to null and fails the numeric comparison with a clear error.
        let items = vec![item(json!({}))];
        let missing_spec = NodeSpec::new("sw", "logic.switch")
            .with_params(json!({ "match_mode": "first", "rules": rules }));
        let ctx = FakeContext::builder(missing_spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        let err = node
            .execute(&ctx, PortMap::from([(MAIN_PORT.to_owned(), items)]))
            .await
            .unwrap_err();
        assert_eq!(err.code, "type_mismatch");
        assert!(err.message.contains("greater_or_equal"));

        // Wrong parameter type for match_mode is rejected.
        let items = vec![item(json!({ "score": 95 }))];
        let wrong_spec = NodeSpec::new("sw", "logic.switch")
            .with_params(json!({ "match_mode": "sometimes", "rules": rules }));
        let ctx = FakeContext::builder(wrong_spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        let err = node
            .execute(&ctx, PortMap::from([(MAIN_PORT.to_owned(), items)]))
            .await
            .unwrap_err();
        assert_eq!(err.code, "invalid_mode");
    }

    #[tokio::test]
    async fn empty_input_and_duplicate_name_error() {
        let node = SwitchNode::new();
        let spec = NodeSpec::new("sw", "logic.switch").with_params(json!({
            "rules": [{ "name": "a", "conditions": { "match": "all", "conditions": [] } }]
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .build();
        let NodeOutcome::Output(ports) = node.execute(&ctx, PortMap::new()).await.unwrap() else {
            panic!()
        };
        assert!(ports["a"].is_empty());
        assert!(ports[FALLBACK_PORT].is_empty());

        let dup_spec = NodeSpec::new("sw", "logic.switch").with_params(json!({
            "rules": [
                { "name": "a", "conditions": { "match": "all", "conditions": [] } },
                { "name": "a", "conditions": { "match": "all", "conditions": [] } }
            ]
        }));
        let items = vec![item(json!({}))];
        let ctx = FakeContext::builder(dup_spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        assert_eq!(
            node.execute(&ctx, PortMap::from([(MAIN_PORT.to_owned(), items)]))
                .await
                .unwrap_err()
                .code,
            "duplicate_output_name"
        );
    }
}
