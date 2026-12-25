//! The `logic.set` step.

use ironpipe_core::{
    Item, JsonMap, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::Value;

const FORBIDDEN_SEGMENTS: &[&str] = &["__proto__", "constructor", "prototype"];
const MAX_PATH_LEN: usize = 512;

struct SetNode {
    descriptor: NodeDescriptor,
}

fn field_fields() -> Vec<ParamField> {
    vec![
        ParamField::new("path", "Field path", ParamKind::Text)
            .required()
            .help(
                "The field path on each item, such as name or customer.email. Add, \
                 replace, and remove use this path; keep copies what it finds there.",
            ),
        ParamField::new("value", "Value", ParamKind::Json)
            .expressions()
            .help(
                "The value to set. It can be any JSON value, and expressions keep their \
                 type. Not used by remove or keep.",
            ),
    ]
}

impl SetNode {
    fn new() -> Self {
        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.set",
                version: 1,
                name: "Set",
                description: "Add, replace, remove, or keep only listed fields on each item.",
                group: NodeGroup::Logic,
                icon: "pencil",
                inputs: vec![MAIN_PORT],
                params: vec![
                    ParamField::new(
                        "mode",
                        "Operation",
                        ParamKind::Select(vec![
                            SelectOption {
                                value: "add",
                                label: "Add or update fields",
                            },
                            SelectOption {
                                value: "replace",
                                label: "Replace the item with these fields",
                            },
                            SelectOption {
                                value: "remove",
                                label: "Remove fields",
                            },
                            SelectOption {
                                value: "keep",
                                label: "Keep only these fields",
                            },
                        ]),
                    )
                    .default_value("add")
                    .help(
                        "Add or update keeps other fields. Replace builds a new item from \
                         the listed fields. Remove deletes the listed paths. Keep only \
                         copies the listed paths and drops the rest.",
                    ),
                    ParamField::new("fields", "Fields", ParamKind::List(field_fields()))
                        .required()
                        .help(
                            "List each field path. Nested paths use dots, such as \
                             order.customer.name.",
                        ),
                ],
                safe_to_repeat: true,
            },
        }
    }
}

/// Splits and checks a dot path. Forbidden segments protect scripts from prototype
/// changes when the data reaches JavaScript.
pub(crate) fn parse_path(path: &str) -> Result<Vec<String>, String> {
    if path.is_empty() {
        return Err("Enter a field path, such as name or user.email.".into());
    }
    if path != path.trim() {
        return Err("Remove the spaces at the start or end of the field path.".into());
    }
    if path.len() > MAX_PATH_LEN {
        return Err(format!(
            "The field path is too long. Keep it under {MAX_PATH_LEN} characters."
        ));
    }
    let mut segments = Vec::new();
    for segment in path.split('.') {
        if segment.is_empty() {
            return Err("Use dot paths with a field name between dots, such as user.email.".into());
        }
        if FORBIDDEN_SEGMENTS.contains(&segment) {
            return Err(format!(
                "The field path uses \"{segment}\", which is not allowed. Choose another \
                 field name."
            ));
        }
        if segment.chars().any(char::is_control) {
            return Err(
                "The field path contains control characters. Use plain field names.".into(),
            );
        }
        segments.push(segment.to_owned());
    }
    Ok(segments)
}

pub(crate) fn get_path<'a>(map: &'a JsonMap, segments: &[String]) -> Option<&'a Value> {
    let (last, parents) = segments.split_last()?;
    let mut current = map;
    for segment in parents {
        match current.get(segment) {
            Some(Value::Object(next)) => current = next,
            _ => return None,
        }
    }
    current.get(last)
}

fn set_path(
    target: &mut JsonMap,
    segments: &[String],
    value: Value,
    original: &str,
) -> Result<(), NodeError> {
    let Some((last, parents)) = segments.split_last() else {
        return Err(NodeError::new(
            "invalid_path",
            "Enter a field path, such as name or user.email.",
        ));
    };
    let mut current = target;
    for (index, segment) in parents.iter().enumerate() {
        let prefix = segments[..=index].join(".");
        let entry = current
            .entry(segment.clone())
            .or_insert_with(|| Value::Object(JsonMap::new()));
        match entry {
            Value::Object(next) => current = next,
            other => {
                return Err(NodeError::new(
                    "invalid_path",
                    format!(
                        "Cannot set {original} because {prefix} is {}. Change the path or \
                         replace {prefix} with an object first.",
                        value_kind(other)
                    ),
                ));
            }
        }
    }
    current.insert(last.clone(), value);
    Ok(())
}

fn remove_path(map: &mut JsonMap, segments: &[String]) -> bool {
    let Some((last, parents)) = segments.split_last() else {
        return false;
    };
    let mut current = map;
    for segment in parents {
        match current.get_mut(segment) {
            Some(Value::Object(next)) => current = next,
            _ => return false,
        }
    }
    current.remove(last).is_some()
}

fn value_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

fn parse_mode(params: &Value) -> Result<&'static str, NodeError> {
    match params.get("mode") {
        None | Some(Value::Null) => Ok("add"),
        Some(Value::String(mode)) if mode == "add" => Ok("add"),
        Some(Value::String(mode)) if mode == "replace" => Ok("replace"),
        Some(Value::String(mode)) if mode == "remove" => Ok("remove"),
        Some(Value::String(mode)) if mode == "keep" => Ok("keep"),
        Some(_) => Err(NodeError::new(
            "invalid_params",
            "Operation must be add, replace, remove, or keep. Choose one in the step \
             settings.",
        )),
    }
}

struct FieldEntry {
    path: String,
    segments: Vec<String>,
    value: Option<Value>,
}

fn parse_entries(params: &Value, mode: &str) -> Result<Vec<FieldEntry>, NodeError> {
    let Some(fields) = params.get("fields").and_then(Value::as_array) else {
        return Err(NodeError::new(
            "invalid_params",
            "Fields must be a list. Add at least one field in the step settings.",
        ));
    };
    if fields.is_empty() {
        return Err(NodeError::new("invalid_params", "Add at least one field."));
    }
    let mut entries = Vec::with_capacity(fields.len());
    for (index, field) in fields.iter().enumerate() {
        let Some(object) = field.as_object() else {
            return Err(NodeError::new(
                "invalid_params",
                format!(
                    "Field {} must be an object with a path and value. Fix it in the step \
                     settings.",
                    index + 1
                ),
            ));
        };
        let raw_path = match object.get("path") {
            Some(Value::String(path)) => path.as_str(),
            _ => {
                return Err(NodeError::new(
                    "invalid_params",
                    format!("Field {} has no path. Enter a field path.", index + 1),
                ));
            }
        };
        let segments = parse_path(raw_path).map_err(|message| {
            NodeError::new("invalid_path", format!("Field {}: {message}", index + 1))
        })?;
        let has_value = object.contains_key("value");
        if matches!(mode, "add" | "replace") && !has_value {
            return Err(NodeError::new(
                "invalid_params",
                format!("Enter a value for {raw_path}."),
            ));
        }
        entries.push(FieldEntry {
            path: raw_path.to_owned(),
            segments,
            value: object.get("value").cloned(),
        });
    }
    Ok(entries)
}

fn transform(source: &JsonMap, mode: &str, entries: &[FieldEntry]) -> Result<JsonMap, NodeError> {
    match mode {
        "add" => {
            let mut json = source.clone();
            for entry in entries {
                let value = entry.value.clone().unwrap_or(Value::Null);
                set_path(&mut json, &entry.segments, value, &entry.path)?;
            }
            Ok(json)
        }
        "replace" => {
            let mut json = JsonMap::new();
            for entry in entries {
                let value = entry.value.clone().unwrap_or(Value::Null);
                set_path(&mut json, &entry.segments, value, &entry.path)?;
            }
            Ok(json)
        }
        "remove" => {
            let mut json = source.clone();
            for entry in entries {
                remove_path(&mut json, &entry.segments);
            }
            Ok(json)
        }
        "keep" => {
            let mut json = JsonMap::new();
            for entry in entries {
                if let Some(value) = get_path(source, &entry.segments) {
                    set_path(&mut json, &entry.segments, value.clone(), &entry.path)?;
                }
            }
            Ok(json)
        }
        other => Err(NodeError::new(
            "invalid_params",
            format!("Unknown Set operation {other:?}. Choose add, replace, remove, or keep."),
        )),
    }
}

#[async_trait]
impl Node for SetNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let Some(object) = params.as_object() else {
            return issues;
        };
        let mode = match object.get("mode") {
            None | Some(Value::Null) => "add",
            Some(Value::String(mode))
                if matches!(mode.as_str(), "add" | "replace" | "remove" | "keep") =>
            {
                mode.as_str()
            }
            Some(_) => {
                issues.push(ParamIssue::new(
                    "mode",
                    "Choose add, replace, remove, or keep.",
                ));
                return issues;
            }
        };
        match object.get("fields") {
            None | Some(Value::Null) => {}
            Some(Value::Array(fields)) => {
                let mut seen: Vec<String> = Vec::new();
                for (i, field) in fields.iter().enumerate() {
                    let Some(entry) = field.as_object() else {
                        // The core validator reports non-object list entries.
                        continue;
                    };
                    let prefix = format!("fields[{i}]");
                    match entry.get("path") {
                        None | Some(Value::Null) => {}
                        Some(Value::String(raw)) => {
                            let trimmed = raw.trim();
                            if trimmed.is_empty() {
                                // The core validator reports blank required fields.
                                continue;
                            }
                            if let Err(message) = parse_path(raw) {
                                issues.push(ParamIssue::new(format!("{prefix}.path"), message));
                                continue;
                            }
                            if seen.iter().any(|path| path == raw) {
                                issues.push(ParamIssue::new(
                                    format!("{prefix}.path"),
                                    format!(
                                        "The field path {raw:?} appears twice. Remove one \
                                         of them."
                                    ),
                                ));
                            } else {
                                seen.push(raw.clone());
                            }
                            if matches!(mode, "add" | "replace") && !entry.contains_key("value") {
                                issues.push(ParamIssue::new(
                                    format!("{prefix}.value"),
                                    format!("Enter a value for {raw}."),
                                ));
                            }
                        }
                        Some(_) => issues.push(ParamIssue::new(
                            format!("{prefix}.path"),
                            "The field path must be text, such as user.name.",
                        )),
                    }
                }
            }
            Some(Value::String(text)) if text.trim().is_empty() => {
                // The core validator reports blank required fields.
            }
            Some(_) => issues.push(ParamIssue::new("fields", "Fields must be a list.")),
        }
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
        let mut items = Vec::new();
        for (index, item) in input.into_values().flatten().enumerate() {
            let params = ctx.params(index).await?;
            let mode = parse_mode(&params)?;
            let entries = parse_entries(&params, mode)?;
            let json = transform(&item.json, mode, &entries)?;
            items.push(Item::new(json));
        }
        let mut output = PortMap::new();
        output.insert(MAIN_PORT.into(), items);
        Ok(NodeOutcome::Output(output))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(SetNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::{Value, json};

    use super::*;

    fn node() -> SetNode {
        SetNode::new()
    }

    fn spec(params: Value) -> NodeSpec {
        NodeSpec::new("shape", "logic.set").with_params(params)
    }

    fn item(value: Value) -> Item {
        match value {
            Value::Object(map) => Item::new(map),
            _ => panic!("item must be an object"),
        }
    }

    async fn run(node: &SetNode, params: Value, items: Vec<Item>) -> Result<Vec<Item>, NodeError> {
        let ctx = FakeContext::builder(spec(params))
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        let mut input = PortMap::new();
        input.insert(MAIN_PORT.into(), items);
        match node.execute(&ctx, input).await? {
            NodeOutcome::Output(out) => Ok(out.get(MAIN_PORT).cloned().unwrap_or_default()),
            NodeOutcome::Suspend(_) => panic!("set does not suspend"),
        }
    }

    #[tokio::test]
    async fn add_updates_and_nests_fields() {
        let node = node();
        let params = json!({
            "mode": "add",
            "fields": [
                {"path": "status", "value": "active"},
                {"path": "customer.tier", "value": "gold"},
                {"path": "count", "value": "{{ $json.count }}"}
            ]
        });
        let out = run(
            &node,
            params,
            vec![item(
                json!({"id": 1, "count": 3, "customer": {"name": "Ana"}}),
            )],
        )
        .await
        .expect("run");
        assert_eq!(
            out[0].json,
            match json!({
                "id": 1,
                "count": 3,
                "status": "active",
                "customer": {"name": "Ana", "tier": "gold"}
            }) {
                Value::Object(map) => map,
                _ => panic!("json object"),
            }
        );
    }

    #[tokio::test]
    async fn replace_builds_a_new_item() {
        let node = node();
        let params = json!({
            "mode": "replace",
            "fields": [
                {"path": "name", "value": "{{ $json.first }}"},
                {"path": "meta.ok", "value": true}
            ]
        });
        let out = run(
            &node,
            params,
            vec![item(json!({"first": "Ana", "drop": 1}))],
        )
        .await
        .expect("run");
        assert_eq!(
            out[0].json,
            match json!({"name": "Ana", "meta": {"ok": true}}) {
                Value::Object(map) => map,
                _ => panic!("json object"),
            }
        );
    }

    #[tokio::test]
    async fn remove_and_keep_use_paths_only() {
        let node = node();
        let params = json!({
            "mode": "remove",
            "fields": [{"path": "secret"}, {"path": "meta.debug"}, {"path": "missing.path"}]
        });
        let out = run(
            &node,
            params,
            vec![item(
                json!({"id": 1, "secret": "x", "meta": {"debug": true, "ok": 1}}),
            )],
        )
        .await
        .expect("run");
        assert_eq!(
            out[0].json,
            match json!({"id": 1, "meta": {"ok": 1}}) {
                Value::Object(map) => map,
                _ => panic!("json object"),
            }
        );
        let params = json!({
            "mode": "keep",
            "fields": [{"path": "id"}, {"path": "meta.ok"}, {"path": "missing"}]
        });
        let out = run(
            &node,
            params,
            vec![item(
                json!({"id": 1, "secret": "x", "meta": {"debug": true, "ok": 1}}),
            )],
        )
        .await
        .expect("run");
        assert_eq!(
            out[0].json,
            match json!({"id": 1, "meta": {"ok": 1}}) {
                Value::Object(map) => map,
                _ => panic!("json object"),
            }
        );
    }

    #[tokio::test]
    async fn empty_input_gives_empty_output() {
        let node = node();
        let params = json!({"mode": "add", "fields": [{"path": "x", "value": 1}]});
        let out = run(&node, params, Vec::new()).await.expect("run");
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn wrong_type_parent_and_prototype_paths_fail() {
        let node = node();
        let params = json!({"mode": "add", "fields": [{"path": "a.b", "value": 1}]});
        let error = run(&node, params, vec![item(json!({"a": "text"}))])
            .await
            .unwrap_err();
        assert_eq!(error.code, "invalid_path");
        assert!(error.message.contains("because a is text"));
        let error = run(
            &node,
            json!({"mode": "add", "fields": [{"path": "__proto__.polluted", "value": true}]}),
            vec![item(json!({"id": 1}))],
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("__proto__"));
        assert!(error.message.contains("not allowed"));
        let error = run(
            &node,
            json!({"mode": "remove", "fields": []}),
            vec![item(json!({"id": 1}))],
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("at least one field"));
        let error = run(
            &node,
            json!({"mode": "add", "fields": [{"path": "x"}]}),
            vec![item(json!({"id": 1}))],
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("Enter a value for x"));
        let error = run(
            &node,
            json!({"mode": "weird", "fields": [{"path": "x", "value": 1}]}),
            vec![item(json!({"id": 1}))],
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("Operation must be"));
        let error = run(
            &node,
            json!({"mode": "add", "fields": [{"path": "a..b", "value": 1}]}),
            vec![item(json!({"id": 1}))],
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("between dots"));
    }

    #[test]
    fn validation_reports_paths_values_duplicates_and_types() {
        let node = node();
        let issues = node.validate(&json!({
            "fields": [
                {"path": "a", "value": 1},
                {"path": "a", "value": 2},
                {"path": "__proto__", "value": 3},
                {"path": "b"},
                {"path": 5, "value": 4}
            ]
        }));
        assert!(
            issues
                .iter()
                .any(|i| i.path == "fields[1].path" && i.message.contains("twice"))
        );
        assert!(
            issues
                .iter()
                .any(|i| i.path == "fields[2].path" && i.message.contains("not allowed"))
        );
        assert!(
            issues
                .iter()
                .any(|i| i.path == "fields[3].value" && i.message.contains("Enter a value"))
        );
        assert!(
            issues
                .iter()
                .any(|i| i.path == "fields[4].path" && i.message.contains("must be text"))
        );
        let issues = node.validate(&json!({"mode": "bogus"}));
        assert_eq!(issues[0].path, "mode");
        let issues = node.validate(&json!({"fields": "nope"}));
        assert_eq!(issues[0].path, "fields");
        let issues = node.validate(&json!({
            "mode": "remove",
            "fields": [{"path": "a"}, {"path": "a.b"}]
        }));
        assert!(issues.is_empty());
        assert_eq!(node.outputs(&json!({})), [MAIN_PORT]);
        let mut registry = NodeRegistry::new();
        register(&mut registry);
    }
}
