//! The `logic.set` step.

use ironpipe_core::{
    Item, JsonMap, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use crate::conditions::{get_by_path, parse_dot_path, validate_dot_path};

struct SetNode {
    descriptor: NodeDescriptor,
}

impl SetNode {
    fn new() -> Self {
        let mode = ParamField::new(
            "mode",
            "Mode",
            ParamKind::Select(vec![
                SelectOption {
                    value: "add_replace",
                    label: "Add or replace fields",
                },
                SelectOption {
                    value: "remove",
                    label: "Remove fields",
                },
                SelectOption {
                    value: "keep_only",
                    label: "Keep only listed fields",
                },
            ]),
        )
        .required()
        .default_value("add_replace");

        let fields = ParamField::new(
            "fields",
            "Fields",
            ParamKind::List(vec![
                ParamField::new("path", "Field path", ParamKind::Text)
                    .required()
                    .help("Dot path such as user.name."),
                ParamField::new(
                    "type",
                    "Type",
                    ParamKind::Select(vec![
                        SelectOption {
                            value: "string",
                            label: "Text",
                        },
                        SelectOption {
                            value: "number",
                            label: "Number",
                        },
                        SelectOption {
                            value: "boolean",
                            label: "Boolean",
                        },
                        SelectOption {
                            value: "json",
                            label: "JSON",
                        },
                        SelectOption {
                            value: "null",
                            label: "Null",
                        },
                    ]),
                )
                .required()
                .default_value("string"),
                ParamField::new("value", "Value", ParamKind::Text)
                    .default_value("")
                    .expressions(),
            ]),
        )
        .default_value(json!([]))
        .show_when("mode", vec![json!("add_replace")]);

        let paths = ParamField::new(
            "paths",
            "Field paths",
            ParamKind::List(vec![
                ParamField::new("path", "Field path", ParamKind::Text)
                    .required()
                    .help("Dot path such as user.secret."),
            ]),
        )
        .default_value(json!([]))
        .show_when("mode", vec![json!("remove"), json!("keep_only")]);

        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.set",
                version: 1,
                name: "Set",
                description: "Adds, replaces, removes, or keeps listed fields on each item.",
                group: NodeGroup::Logic,
                icon: "pen-line",
                inputs: vec![MAIN_PORT],
                params: vec![mode, fields, paths],
                safe_to_repeat: true,
            },
        }
    }
}

fn coerce_typed_value(field_type: &str, raw: &Value, path: &str) -> Result<Value, NodeError> {
    match field_type {
        "null" => Ok(Value::Null),
        "string" => match raw {
            Value::String(s) => Ok(Value::String(s.clone())),
            other => Err(NodeError::new(
                "type_mismatch",
                format!(
                    "Field {path:?} expects text, not {other}. \
                     Change its type or return a string from the expression."
                ),
            )),
        },
        "number" => match raw {
            Value::Number(_) => Ok(raw.clone()),
            Value::String(s) => s
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .ok_or_else(|| {
                    NodeError::new(
                        "type_mismatch",
                        format!(
                            "Field {path:?} expects a finite number, not {s:?}. \
                         Enter a number such as 42 or 3.14."
                        ),
                    )
                }),
            other => Err(NodeError::new(
                "type_mismatch",
                format!(
                    "Field {path:?} expects a number, not {other}. \
                     Enter a number or change the field type."
                ),
            )),
        },
        "boolean" => match raw {
            Value::Bool(_) => Ok(raw.clone()),
            Value::String(s) => match s.trim() {
                "true" => Ok(Value::Bool(true)),
                "false" => Ok(Value::Bool(false)),
                _ => Err(NodeError::new(
                    "type_mismatch",
                    format!("Field {path:?} expects a boolean (true or false), not {s:?}."),
                )),
            },
            other => Err(NodeError::new(
                "type_mismatch",
                format!("Field {path:?} expects a boolean (true or false), not {other}."),
            )),
        },
        "json" => match raw {
            Value::String(s) => serde_json::from_str::<Value>(s).map_err(|err| {
                NodeError::new(
                    "invalid_json",
                    format!("Field {path:?} is not valid JSON: {err}."),
                )
            }),
            other => Ok(other.clone()),
        },
        other => Err(NodeError::new(
            "invalid_type",
            format!(
                "Field {path:?} has unknown type {other:?}. \
                 Use string, number, boolean, json, or null."
            ),
        )),
    }
}

fn set_by_path(
    root: &mut JsonMap,
    segments: &[&str],
    value: Value,
    full_path: &str,
) -> Result<(), NodeError> {
    let Some((last, parents)) = segments.split_last() else {
        return Err(NodeError::new(
            "invalid_path",
            "Enter a field path such as user.email.",
        ));
    };
    let mut current = root;
    for &segment in parents {
        let entry = current
            .entry(segment.to_owned())
            .or_insert_with(|| Value::Object(JsonMap::new()));
        current = entry.as_object_mut().ok_or_else(|| {
            NodeError::new(
                "invalid_path",
                format!("Cannot set {full_path:?} because {segment:?} is not an object."),
            )
        })?;
    }
    current.insert((*last).to_owned(), value);
    Ok(())
}

fn remove_by_path(root: &mut JsonMap, segments: &[&str]) {
    let Some((last, parents)) = segments.split_last() else {
        return;
    };
    let mut current = root;
    for &segment in parents {
        let Some(next) = current.get_mut(segment).and_then(Value::as_object_mut) else {
            return;
        };
        current = next;
    }
    current.remove(*last);
}

#[async_trait]
impl Node for SetNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("add_replace");
        match mode {
            "add_replace" => {
                if let Some(fields) = params.get("fields").and_then(Value::as_array) {
                    for (i, field) in fields.iter().enumerate() {
                        if let Some(path) = field.get("path").and_then(Value::as_str)
                            && let Some(issue) =
                                validate_dot_path(path, &format!("fields[{i}].path"))
                        {
                            issues.push(issue);
                        }
                    }
                }
            }
            "remove" | "keep_only" => {
                if let Some(paths) = params.get("paths").and_then(Value::as_array) {
                    for (i, entry) in paths.iter().enumerate() {
                        if let Some(path) = entry.get("path").and_then(Value::as_str)
                            && let Some(issue) =
                                validate_dot_path(path, &format!("paths[{i}].path"))
                        {
                            issues.push(issue);
                        }
                    }
                }
            }
            other => issues.push(ParamIssue::new(
                "mode",
                format!("Unknown mode {other:?}. Use add_replace, remove, or keep_only."),
            )),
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
        let mut out = Vec::with_capacity(items.len());

        for (index, item) in items.into_iter().enumerate() {
            let params = ctx.params(index).await?;
            let mode = params
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("add_replace");

            let new_json = match mode {
                "add_replace" => {
                    let mut map = item.json;
                    let fields = params
                        .get("fields")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    for field in fields {
                        let path = field.get("path").and_then(Value::as_str).ok_or_else(|| {
                            NodeError::new(
                                "invalid_path",
                                "Each field entry needs a text \"path\".",
                            )
                        })?;
                        let segments = parse_dot_path(path)?;
                        let field_type = field
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or("string");
                        let raw_value = field.get("value").unwrap_or(&Value::Null);
                        let typed = coerce_typed_value(field_type, raw_value, path)?;
                        set_by_path(&mut map, &segments, typed, path)?;
                    }
                    map
                }
                "remove" => {
                    let mut map = item.json;
                    let paths = params
                        .get("paths")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    for entry in paths {
                        let path = entry.get("path").and_then(Value::as_str).ok_or_else(|| {
                            NodeError::new("invalid_path", "Each path entry needs a text \"path\".")
                        })?;
                        let segments = parse_dot_path(path)?;
                        remove_by_path(&mut map, &segments);
                    }
                    map
                }
                "keep_only" => {
                    let mut kept = JsonMap::new();
                    let paths = params
                        .get("paths")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    for entry in paths {
                        let path = entry.get("path").and_then(Value::as_str).ok_or_else(|| {
                            NodeError::new("invalid_path", "Each path entry needs a text \"path\".")
                        })?;
                        let segments = parse_dot_path(path)?;
                        if let Some(value) = get_by_path(&item.json, &segments) {
                            set_by_path(&mut kept, &segments, value.clone(), path)?;
                        }
                    }
                    kept
                }
                other => {
                    return Err(NodeError::new(
                        "invalid_mode",
                        format!("Unknown mode {other:?}. Use add_replace, remove, or keep_only."),
                    ));
                }
            };

            out.push(Item::new(new_json));
        }

        Ok(NodeOutcome::Output(PortMap::from([(
            MAIN_PORT.to_owned(),
            out,
        )])))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(SetNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{NodeSpec, testkit::FakeContext};

    use super::*;

    fn item(v: Value) -> Item {
        Item::new(v.as_object().unwrap().clone())
    }

    #[test]
    fn descriptor_snapshot() {
        let node = SetNode::new();
        insta::assert_json_snapshot!("set_descriptor", node.descriptor());
    }

    #[tokio::test]
    async fn add_replace_typed_and_dot_paths() {
        let node = SetNode::new();
        let spec = NodeSpec::new("s", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [
                { "path": "user.name", "type": "string", "value": "{{ $json.name }}" },
                { "path": "user.age", "type": "number", "value": "30" },
                { "path": "active", "type": "boolean", "value": "true" },
                { "path": "meta", "type": "json", "value": "{\"role\":\"admin\"}" },
                { "path": "cleared", "type": "null", "value": "ignored" }
            ]
        }));
        let items = vec![item(json!({ "name": "Ada", "old": 1 }))];
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        let out = node
            .execute(&ctx, PortMap::from([(MAIN_PORT.to_owned(), items)]))
            .await
            .unwrap();
        let NodeOutcome::Output(ports) = out else {
            panic!()
        };
        assert_eq!(
            Value::Object(ports[MAIN_PORT][0].json.clone()),
            json!({
                "name": "Ada",
                "old": 1,
                "user": { "name": "Ada", "age": 30.0 },
                "active": true,
                "meta": { "role": "admin" },
                "cleared": null
            })
        );
    }

    #[tokio::test]
    async fn remove_and_keep_only() {
        let node = SetNode::new();
        let items = vec![item(json!({ "a": 1, "b": { "c": 2, "d": 3 } }))];

        let rm_spec = NodeSpec::new("s", "logic.set").with_params(json!({
            "mode": "remove",
            "paths": [{ "path": "b.c" }, { "path": "missing.path" }]
        }));
        let ctx = FakeContext::builder(rm_spec)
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
        assert_eq!(
            Value::Object(ports[MAIN_PORT][0].json.clone()),
            json!({ "a": 1, "b": { "d": 3 } })
        );

        let keep_spec = NodeSpec::new("s", "logic.set").with_params(json!({
            "mode": "keep_only",
            "paths": [{ "path": "b.c" }, { "path": "missing" }]
        }));
        let ctx = FakeContext::builder(keep_spec)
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
        assert_eq!(
            Value::Object(ports[MAIN_PORT][0].json.clone()),
            json!({ "b": { "c": 2 } })
        );
    }

    #[tokio::test]
    async fn rejects_proto_pollution_and_empty_or_wrong_types() {
        let node = SetNode::new();
        assert!(
            !node
                .validate(&json!({
                    "mode": "add_replace",
                    "fields": [{ "path": "__proto__.polluted", "type": "boolean", "value": "true" }]
                }))
                .is_empty()
        );

        let items = vec![item(json!({ "a": "not-an-object" }))];
        let spec = NodeSpec::new("s", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [{ "path": "__proto__.x", "type": "string", "value": "bad" }]
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        assert_eq!(
            node.execute(&ctx, PortMap::from([(MAIN_PORT.to_owned(), items.clone())]))
                .await
                .unwrap_err()
                .code,
            "invalid_path"
        );

        let non_obj_parent = NodeSpec::new("s", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [{ "path": "a.b", "type": "string", "value": "x" }]
        }));
        let ctx = FakeContext::builder(non_obj_parent)
            .descriptor(node.descriptor())
            .items(items.clone())
            .build();
        assert_eq!(
            node.execute(&ctx, PortMap::from([(MAIN_PORT.to_owned(), items)]))
                .await
                .unwrap_err()
                .code,
            "invalid_path"
        );

        let wrong_num = NodeSpec::new("s", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [{ "path": "n", "type": "number", "value": "abc" }]
        }));
        let ctx = FakeContext::builder(wrong_num)
            .descriptor(node.descriptor())
            .items(vec![item(json!({}))])
            .build();
        assert_eq!(
            node.execute(
                &ctx,
                PortMap::from([(MAIN_PORT.to_owned(), vec![item(json!({}))])])
            )
            .await
            .unwrap_err()
            .code,
            "type_mismatch"
        );

        let empty_ctx = FakeContext::builder(NodeSpec::new("s", "logic.set"))
            .descriptor(node.descriptor())
            .build();
        assert_eq!(
            node.execute(&empty_ctx, PortMap::new()).await.unwrap(),
            NodeOutcome::Output(PortMap::from([(MAIN_PORT.to_owned(), Vec::new())]))
        );
    }
}
