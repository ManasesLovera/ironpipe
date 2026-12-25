//! The `logic.set` step.

use std::sync::LazyLock;

use ironpipe_core::{
    Item, JsonMap, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Map, Value, json};

use crate::conditions::{parse_dot_path, validate_dot_path, value_type_name};

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "logic.set",
    version: 1,
    name: "Set",
    description: "Adds, replaces, removes, or keeps only selected fields.",
    group: NodeGroup::Logic,
    icon: "sliders-horizontal",
    inputs: vec![MAIN_PORT],
    params: vec![
        ParamField::new(
            "mode",
            "Mode",
            ParamKind::Select(vec![
                SelectOption {
                    value: "set",
                    label: "Add or replace fields",
                },
                SelectOption {
                    value: "remove",
                    label: "Remove fields",
                },
                SelectOption {
                    value: "keep",
                    label: "Keep only fields",
                },
            ]),
        )
        .default_value("set"),
        ParamField::new(
            "fields",
            "Fields",
            ParamKind::List(vec![
                ParamField::new("path", "Field path", ParamKind::Text)
                    .required()
                    .expressions()
                    .help("Dot path such as user.name. Prototype keys are blocked."),
                ParamField::new("value", "Value", ParamKind::Json)
                    .required()
                    .expressions(),
            ]),
        )
        .default_value(json!([]))
        .show_when("mode", vec![json!("set")]),
        ParamField::new(
            "paths",
            "Field paths",
            ParamKind::List(vec![
                ParamField::new("path", "Field path", ParamKind::Text)
                    .required()
                    .expressions()
                    .help("Dot path such as user.password. Prototype keys are blocked."),
            ]),
        )
        .default_value(json!([]))
        .show_when("mode", vec![json!("remove"), json!("keep")]),
    ],
    safe_to_repeat: true,
});

struct SetNode;

#[async_trait]
impl Node for SetNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let mode = params.get("mode").and_then(Value::as_str).unwrap_or("set");
        if !matches!(mode, "set" | "remove" | "keep") {
            issues.push(ParamIssue::new(
                "mode",
                format!("Invalid mode {mode:?}. Choose \"set\", \"remove\", or \"keep\"."),
            ));
        }
        let list_key = if mode == "set" { "fields" } else { "paths" };
        if let Some(entries) = params.get(list_key).and_then(Value::as_array) {
            for (i, entry) in entries.iter().enumerate() {
                if let Some(path) = entry.get("path").and_then(Value::as_str)
                    && !path.contains("{{")
                    && let Some(issue) = validate_dot_path(path, format!("{list_key}[{i}].path"))
                {
                    issues.push(issue);
                }
            }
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
            let resolved = ctx.params(index).await?;
            let params = resolved.as_object().ok_or_else(|| {
                NodeError::new(
                    "invalid_params",
                    format!(
                        "Set parameters must be an object, got {}.",
                        value_type_name(&resolved)
                    ),
                )
            })?;
            let mode = params.get("mode").and_then(Value::as_str).unwrap_or("set");
            let next = match mode {
                "set" => apply_set(item.json, params, index)?,
                "remove" => apply_remove(item.json, params, index)?,
                "keep" => apply_keep(&item.json, params, index)?,
                other => {
                    return Err(NodeError::new(
                        "invalid_params",
                        format!(
                            "Unknown Set mode {other:?}. Use \"set\", \"remove\", or \"keep\"."
                        ),
                    ));
                }
            };
            out.push(Item::new(next));
        }

        Ok(NodeOutcome::Output(PortMap::from([(
            MAIN_PORT.to_owned(),
            out,
        )])))
    }
}

fn apply_set(
    mut json: JsonMap,
    params: &Map<String, Value>,
    item_index: usize,
) -> Result<JsonMap, NodeError> {
    let entries = match params.get("fields") {
        Some(Value::Array(list)) => list.as_slice(),
        Some(other) => {
            return Err(NodeError::new(
                "invalid_params",
                format!(
                    "Item {item_index}: fields must be an array, got {}.",
                    value_type_name(other)
                ),
            ));
        }
        None => &[],
    };
    for (i, entry) in entries.iter().enumerate() {
        let obj = entry.as_object().ok_or_else(|| {
            NodeError::new(
                "invalid_params",
                format!(
                    "Item {item_index}, fields[{i}]: expected an object, got {}.",
                    value_type_name(entry)
                ),
            )
        })?;
        let path_str = obj.get("path").and_then(Value::as_str).ok_or_else(|| {
            NodeError::new(
                "invalid_params",
                format!("Item {item_index}, fields[{i}].path must be a string."),
            )
        })?;
        let segments = parse_dot_path(path_str)?;
        let value = obj.get("value").cloned().unwrap_or(Value::Null);
        set_at_path(&mut json, &segments, value, path_str)?;
    }
    Ok(json)
}

fn apply_remove(
    mut json: JsonMap,
    params: &Map<String, Value>,
    item_index: usize,
) -> Result<JsonMap, NodeError> {
    for path_str in extract_paths(params, item_index)? {
        let segments = parse_dot_path(path_str)?;
        remove_at_path(&mut json, &segments);
    }
    Ok(json)
}

fn apply_keep(
    json: &JsonMap,
    params: &Map<String, Value>,
    item_index: usize,
) -> Result<JsonMap, NodeError> {
    let mut kept = JsonMap::new();
    for path_str in extract_paths(params, item_index)? {
        let segments = parse_dot_path(path_str)?;
        if let Some(value) = get_at_path(json, &segments) {
            set_at_path(&mut kept, &segments, value.clone(), path_str)?;
        }
    }
    Ok(kept)
}

fn extract_paths(params: &Map<String, Value>, item_index: usize) -> Result<Vec<&str>, NodeError> {
    let entries = match params.get("paths") {
        Some(Value::Array(list)) => list.as_slice(),
        Some(other) => {
            return Err(NodeError::new(
                "invalid_params",
                format!(
                    "Item {item_index}: paths must be an array, got {}.",
                    value_type_name(other)
                ),
            ));
        }
        None => &[],
    };
    let mut paths = Vec::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        let path_str = entry
            .as_object()
            .and_then(|o| o.get("path"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                NodeError::new(
                    "invalid_params",
                    format!("Item {item_index}, paths[{i}].path must be a string."),
                )
            })?;
        paths.push(path_str);
    }
    Ok(paths)
}

fn get_at_path<'a>(root: &'a JsonMap, segments: &[&str]) -> Option<&'a Value> {
    let (first, rest) = segments.split_first()?;
    let mut current = root.get(*first)?;
    for segment in rest {
        current = current.as_object()?.get(*segment)?;
    }
    Some(current)
}

fn set_at_path(
    root: &mut JsonMap,
    segments: &[&str],
    value: Value,
    full_path: &str,
) -> Result<(), NodeError> {
    let Some((last, parents)) = segments.split_last() else {
        return Ok(());
    };
    let mut current = root;
    for segment in parents {
        let entry = current
            .entry((*segment).to_owned())
            .or_insert_with(|| Value::Object(JsonMap::new()));
        current = entry.as_object_mut().ok_or_else(|| {
            NodeError::new(
                "path_conflict",
                format!(
                    "Cannot set {full_path:?} because {segment:?} is not an object. \
                     Remove or replace that field first."
                ),
            )
        })?;
    }
    current.insert((*last).to_owned(), value);
    Ok(())
}

fn remove_at_path(root: &mut JsonMap, segments: &[&str]) {
    let Some((last, parents)) = segments.split_last() else {
        return;
    };
    let mut current = root;
    for segment in parents {
        let Some(next) = current.get_mut(*segment).and_then(Value::as_object_mut) else {
            return;
        };
        current = next;
    }
    current.remove(*last);
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(SetNode);
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{NodeSpec, testkit::FakeContext};
    use serde_json::json;

    use super::*;

    fn item(value: Value) -> Item {
        Item::new(value.as_object().unwrap().clone())
    }

    async fn run(params: Value, items: Vec<Item>) -> Result<PortMap, NodeError> {
        let spec = NodeSpec::new("s", "logic.set").with_params(params);
        let ctx = FakeContext::builder(spec)
            .descriptor(&DESCRIPTOR)
            .items(items.clone())
            .build();
        let input = PortMap::from([(MAIN_PORT.to_owned(), items)]);
        match SetNode.execute(&ctx, input).await? {
            NodeOutcome::Output(map) => Ok(map),
            NodeOutcome::Suspend(_) => panic!("unexpected suspend"),
        }
    }

    #[tokio::test]
    async fn set_add_replace_and_nested_paths() {
        let out = run(
            json!({
                "mode": "set",
                "fields": [
                    { "path": "user.name", "value": "Ada" },
                    { "path": "count", "value": 42 },
                    { "path": "active", "value": true }
                ]
            }),
            vec![item(json!({ "count": 1, "existing": "ok" }))],
        )
        .await
        .unwrap();
        assert_eq!(
            Value::Object(out[MAIN_PORT][0].json.clone()),
            json!({ "count": 42, "existing": "ok", "user": { "name": "Ada" }, "active": true })
        );
    }

    #[tokio::test]
    async fn remove_and_keep_fields() {
        let removed = run(
            json!({
                "mode": "remove",
                "paths": [{ "path": "user.secret" }, { "path": "missing.path" }]
            }),
            vec![item(
                json!({ "user": { "name": "Ada", "secret": "x" }, "id": 1 }),
            )],
        )
        .await
        .unwrap();
        assert_eq!(
            Value::Object(removed[MAIN_PORT][0].json.clone()),
            json!({ "user": { "name": "Ada" }, "id": 1 })
        );

        let kept = run(
            json!({
                "mode": "keep",
                "paths": [{ "path": "user.name" }, { "path": "absent" }]
            }),
            vec![item(
                json!({ "user": { "name": "Ada", "secret": "x" }, "id": 1 }),
            )],
        )
        .await
        .unwrap();
        assert_eq!(
            Value::Object(kept[MAIN_PORT][0].json.clone()),
            json!({ "user": { "name": "Ada" } })
        );
    }

    #[tokio::test]
    async fn empty_input_returns_empty_output() {
        let out = run(json!({ "mode": "set", "fields": [] }), vec![])
            .await
            .unwrap();
        assert!(out[MAIN_PORT].is_empty());
    }

    #[tokio::test]
    async fn blocks_prototype_pollution_and_type_conflicts() {
        let err = run(
            json!({ "mode": "set", "fields": [{ "path": "__proto__.polluted", "value": true }] }),
            vec![item(json!({}))],
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "forbidden_path");

        let err = run(
            json!({ "mode": "set", "fields": [{ "path": "a.b", "value": 1 }] }),
            vec![item(json!({ "a": "not-an-object" }))],
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "path_conflict");
    }

    #[tokio::test]
    async fn wrong_type_fields_returns_error() {
        let err = run(
            json!({ "mode": "set", "fields": "not-an-array" }),
            vec![item(json!({}))],
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "invalid_params");
    }
}
