//! The `logic.switch` step.

use ironpipe_core::{
    Item, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::Value;

use crate::conditions;

const FALLBACK_PORT: &str = "fallback";
const RESERVED_PORTS: &[&str] = &["fallback", "error"];

struct SwitchNode {
    descriptor: NodeDescriptor,
}

fn rule_fields() -> Vec<ParamField> {
    let mut fields = vec![
        ParamField::new("name", "Output name", ParamKind::Text)
            .required()
            .help(
                "Name of the output for this rule. It appears on the step and in \
                 connections, so keep it short and unique.",
            ),
    ];
    fields.extend(conditions::condition_fields());
    fields
}

impl SwitchNode {
    fn new() -> Self {
        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.switch",
                version: 1,
                name: "Switch",
                description: "Send each item to the named outputs of matching rules.",
                group: NodeGroup::Logic,
                icon: "split",
                inputs: vec![MAIN_PORT],
                params: vec![
                    ParamField::new(
                        "mode",
                        "Matching",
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
                    .default_value("first")
                    .help(
                        "Use the first rule that matches, or send each item to every rule \
                         that matches.",
                    ),
                    ParamField::new("rules", "Rules", ParamKind::List(rule_fields()))
                        .required()
                        .help(
                            "Rules are checked from top to bottom. Items that match no rule \
                             go to the fallback output.",
                        ),
                ],
                safe_to_repeat: true,
            },
        }
    }
}

fn invalid_params(message: impl Into<String>) -> NodeError {
    NodeError::new("invalid_params", message)
}

fn parse_mode(params: &Value) -> Result<&'static str, NodeError> {
    match params.get("mode") {
        None | Some(Value::Null) => Ok("first"),
        Some(Value::String(mode)) if mode == "first" => Ok("first"),
        Some(Value::String(mode)) if mode == "all" => Ok("all"),
        Some(_) => Err(invalid_params(
            "Matching must be first or all. Choose one in the step settings.",
        )),
    }
}

/// Checks a rule's output name, without the duplicate check.
fn check_rule_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter an output name for this rule.".into());
    }
    if name.contains("{{") || name.contains("}}") {
        return Err(
            "Output names cannot contain expressions. Use a fixed name without {{ or }}.".into(),
        );
    }
    if RESERVED_PORTS.contains(&name) {
        return Err(format!(
            "The output name \"{name}\" is reserved. Choose another name."
        ));
    }
    Ok(name)
}

fn rule_names(params: &Value) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(rules) = params.get("rules").and_then(Value::as_array) {
        for rule in rules {
            if let Some(raw) = rule.get("name").and_then(Value::as_str) {
                let name = raw.trim();
                if !name.is_empty() && !names.iter().any(|known| known == name) {
                    names.push(name.to_owned());
                }
            }
        }
    }
    names
}

fn parse_rule_names(params: &Value) -> Result<Vec<String>, NodeError> {
    let Some(rules) = params.get("rules").and_then(Value::as_array) else {
        return Err(invalid_params(
            "Rules must be a list. Add at least one rule in the step settings.",
        ));
    };
    if rules.is_empty() {
        return Err(invalid_params("Add at least one rule."));
    }
    let mut names: Vec<String> = Vec::with_capacity(rules.len());
    for (index, rule) in rules.iter().enumerate() {
        let Some(object) = rule.as_object() else {
            return Err(invalid_params(format!(
                "Rule {} must be an object with a name and a condition. Fix it in the step \
                 settings.",
                index + 1
            )));
        };
        let raw = match object.get("name") {
            Some(Value::String(name)) => name.as_str(),
            _ => {
                return Err(invalid_params(format!(
                    "Rule {} has no output name. Give each rule a name.",
                    index + 1
                )));
            }
        };
        let name = check_rule_name(raw)
            .map_err(|message| invalid_params(format!("Rule {}: {message}", index + 1)))?;
        if names.iter().any(|known| known == name) {
            return Err(invalid_params(format!(
                "Rule {} uses the output name {name:?} more than once. Give each rule a \
                 different name.",
                index + 1
            )));
        }
        names.push(name.to_owned());
    }
    Ok(names)
}

#[async_trait]
impl Node for SwitchNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let Some(object) = params.as_object() else {
            return issues;
        };
        match object.get("mode") {
            None | Some(Value::Null) => {}
            Some(Value::String(mode)) if mode == "first" || mode == "all" => {}
            Some(_) => issues.push(ParamIssue::new("mode", "Choose first or all.")),
        }
        match object.get("rules") {
            None | Some(Value::Null) => {}
            Some(Value::Array(rules)) => {
                let mut seen: Vec<(String, usize)> = Vec::new();
                for (i, rule) in rules.iter().enumerate() {
                    let Some(rule_obj) = rule.as_object() else {
                        // The core validator reports non-object list entries.
                        continue;
                    };
                    let prefix = format!("rules[{i}]");
                    match rule_obj.get("name") {
                        None | Some(Value::Null) => {}
                        Some(Value::String(raw)) => {
                            let name = raw.trim();
                            if !name.is_empty() {
                                if let Err(message) = check_rule_name(raw) {
                                    issues.push(ParamIssue::new(format!("{prefix}.name"), message));
                                } else if let Some((_, first)) =
                                    seen.iter().find(|(known, _)| known == name)
                                {
                                    issues.push(ParamIssue::new(
                                        format!("{prefix}.name"),
                                        format!(
                                            "The output name {name:?} is already used by \
                                             rule {}. Give each rule a different name.",
                                            first + 1
                                        ),
                                    ));
                                } else {
                                    seen.push((name.to_owned(), i));
                                }
                            }
                        }
                        Some(_) => issues.push(ParamIssue::new(
                            format!("{prefix}.name"),
                            "The output name must be text.",
                        )),
                    }
                    conditions::validate_condition_params(rule, &prefix, &mut issues);
                }
            }
            Some(Value::String(text)) if text.trim().is_empty() => {
                // The core validator reports blank required fields.
            }
            Some(_) => issues.push(ParamIssue::new("rules", "Rules must be a list.")),
        }
        issues
    }

    fn outputs(&self, params: &Value) -> Vec<String> {
        let mut names = rule_names(params);
        if !names.iter().any(|name| name == FALLBACK_PORT) {
            names.push(FALLBACK_PORT.to_owned());
        }
        names
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let items: Vec<Item> = input.into_values().flatten().collect();
        let raw_params = ctx.node().params.clone();
        let mode = parse_mode(&raw_params)?;
        let names = parse_rule_names(&raw_params)?;
        let mut output = PortMap::new();
        for name in &names {
            output.insert(name.clone(), Vec::new());
        }
        output.insert(FALLBACK_PORT.to_owned(), Vec::new());
        if items.is_empty() {
            return Ok(NodeOutcome::Output(output));
        }
        for (index, item) in items.into_iter().enumerate() {
            let params = ctx.params(index).await?;
            let rules = params
                .get("rules")
                .and_then(Value::as_array)
                .ok_or_else(|| invalid_params("Rules must be a list."))?;
            if rules.len() != names.len() {
                return Err(invalid_params(
                    "The number of rules changed while resolving expressions. Output names \
                     cannot use expressions.",
                ));
            }
            let mut matched = Vec::new();
            for (rule_index, rule) in rules.iter().enumerate() {
                let result = conditions::evaluate_condition_params(rule).map_err(|error| {
                    NodeError::new(
                        "condition_error",
                        format!(
                            "Item {}, rule {} ({}): {}",
                            index + 1,
                            rule_index + 1,
                            names[rule_index],
                            error.message
                        ),
                    )
                })?;
                if result {
                    matched.push(rule_index);
                    if mode == "first" {
                        break;
                    }
                }
            }
            if matched.is_empty() {
                if let Some(port) = output.get_mut(FALLBACK_PORT) {
                    port.push(item);
                }
            } else {
                for rule_index in matched {
                    if let Some(port) = output.get_mut(&names[rule_index]) {
                        port.push(item.clone());
                    }
                }
            }
        }
        Ok(NodeOutcome::Output(output))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(SwitchNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::{Value, json};

    use super::*;

    fn node() -> SwitchNode {
        SwitchNode::new()
    }

    fn spec(params: Value) -> NodeSpec {
        NodeSpec::new("route", "logic.switch").with_params(params)
    }

    fn item(value: Value) -> Item {
        match value {
            Value::Object(map) => Item::new(map),
            _ => panic!("item must be an object"),
        }
    }

    fn rule(name: &str, left: &str, operator: &str, right: Value) -> Value {
        json!({
            "name": name,
            "mode": "conditions",
            "conditions": {
                "match": "all",
                "conditions": [{"left": left, "operator": operator, "right": right}]
            }
        })
    }

    async fn run(node: &SwitchNode, params: Value, items: Vec<Item>) -> Result<PortMap, NodeError> {
        let ctx = FakeContext::builder(spec(params))
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        let mut input = PortMap::new();
        input.insert(MAIN_PORT.into(), items);
        match node.execute(&ctx, input).await? {
            NodeOutcome::Output(out) => Ok(out),
            NodeOutcome::Suspend(_) => panic!("switch does not suspend"),
        }
    }

    #[tokio::test]
    async fn first_match_and_fallback() {
        let node = node();
        let params = json!({
            "mode": "first",
            "rules": [
                rule("urgent", "{{ $json.priority }}", "equals", json!("high")),
                rule("normal", "{{ $json.priority }}", "equals", json!("normal"))
            ]
        });
        let items = vec![
            item(json!({"priority": "high"})),
            item(json!({"priority": "normal"})),
            item(json!({"priority": "low"})),
        ];
        let out = run(&node, params, items).await.expect("run");
        assert_eq!(out["urgent"].len(), 1);
        assert_eq!(out["normal"].len(), 1);
        assert_eq!(out["fallback"].len(), 1);
        assert_eq!(out["fallback"][0].json["priority"], json!("low"));
    }

    #[tokio::test]
    async fn all_matches_sends_copies_to_every_rule() {
        let node = node();
        let params = json!({
            "mode": "all",
            "rules": [
                rule("has_name", "{{ $json.name }}", "exists", json!(null)),
                rule("is_open", "{{ $json.status }}", "equals", json!("open"))
            ]
        });
        let items = vec![
            item(json!({"name": "a", "status": "open"})),
            item(json!({"status": "closed"})),
        ];
        let out = run(&node, params, items).await.expect("run");
        assert_eq!(out["has_name"].len(), 1);
        assert_eq!(out["is_open"].len(), 1);
        assert_eq!(out["fallback"].len(), 1);
    }

    #[tokio::test]
    async fn empty_input_produces_empty_outputs() {
        let node = node();
        let params = json!({"rules": [rule("a", "{{ $json.x }}", "equals", json!(1))]});
        let out = run(&node, params, Vec::new()).await.expect("run");
        assert!(out["a"].is_empty());
        assert!(out["fallback"].is_empty());
    }

    #[tokio::test]
    async fn missing_field_and_wrong_type_fail_with_fix() {
        let node = node();
        let params = json!({
            "rules": [rule("big", "{{ $json.count }}", "greater", json!(5))]
        });
        let error = run(&node, params.clone(), vec![item(json!({"count": "10"}))])
            .await
            .unwrap_err();
        assert!(error.message.contains("Item 1, rule 1 (big)"));
        assert!(error.message.contains("compares numbers"));
        let error = run(&node, params, vec![item(json!({}))]).await.unwrap_err();
        assert!(error.message.contains("missing (null)"));
    }

    #[tokio::test]
    async fn rejects_invalid_names_at_run_time() {
        let node = node();
        let collision = json!({
            "rules": [
                rule("same", "{{ $json.x }}", "equals", json!(1)),
                rule("same", "{{ $json.x }}", "equals", json!(2))
            ]
        });
        let error = run(&node, collision, vec![item(json!({"x": 1}))])
            .await
            .unwrap_err();
        assert_eq!(error.code, "invalid_params");
        assert!(error.message.contains("more than once"));
        let reserved = json!({"rules": [rule("fallback", "{{ $json.x }}", "equals", json!(1))]});
        let error = run(&node, reserved, vec![item(json!({"x": 1}))])
            .await
            .unwrap_err();
        assert!(error.message.contains("reserved"));
        let expression =
            json!({"rules": [rule("{{ $json.name }}", "{{ $json.x }}", "equals", json!(1))]});
        let error = run(&node, expression, vec![item(json!({"x": 1}))])
            .await
            .unwrap_err();
        assert!(error.message.contains("cannot contain expressions"));
    }

    #[test]
    fn validation_reports_name_collisions_expressions_and_reserved_names() {
        let node = node();
        let issues = node.validate(&json!({
            "rules": [
                rule("a", "{{ $json.x }}", "equals", json!(1)),
                rule("a", "{{ $json.x }}", "equals", json!(2)),
                rule("fallback", "{{ $json.x }}", "equals", json!(3)),
                rule("{{ $json.name }}", "{{ $json.x }}", "equals", json!(4)),
                rule("error", "{{ $json.x }}", "equals", json!(5))
            ]
        }));
        assert_eq!(issues.len(), 4);
        assert!(
            issues
                .iter()
                .any(|i| i.path == "rules[1].name" && i.message.contains("already used"))
        );
        assert!(
            issues
                .iter()
                .any(|i| i.path == "rules[2].name" && i.message.contains("reserved"))
        );
        assert!(
            issues
                .iter()
                .any(|i| i.path == "rules[3].name" && i.message.contains("expressions"))
        );
        assert!(
            issues
                .iter()
                .any(|i| i.path == "rules[4].name" && i.message.contains("reserved"))
        );
        assert_eq!(
            node.outputs(&json!({"rules": [rule("a", "{{ $json.x }}", "equals", json!(1))]})),
            ["a", "fallback"]
        );
        let issues = node.validate(&json!({"rules": "nope"}));
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "rules");
    }
}
