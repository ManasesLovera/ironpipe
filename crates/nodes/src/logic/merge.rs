//! The `logic.merge` step.

use std::collections::{HashMap, HashSet};

use ironpipe_core::{
    Item, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use crate::conditions::{get_by_path, parse_dot_path, validate_dot_path};

const INPUT_A: &str = "input_a";
const INPUT_B: &str = "input_b";

struct MergeNode {
    descriptor: NodeDescriptor,
}

impl MergeNode {
    fn new() -> Self {
        let mode = ParamField::new(
            "mode",
            "Mode",
            ParamKind::Select(vec![
                SelectOption {
                    value: "append",
                    label: "Append",
                },
                SelectOption {
                    value: "position",
                    label: "Combine by position",
                },
                SelectOption {
                    value: "match_field",
                    label: "Combine by matching field",
                },
            ]),
        )
        .required()
        .default_value("append");

        let match_field = ParamField::new("match_field", "Match field", ParamKind::Text)
            .required()
            .help("Dot path to the field that matches items from both inputs.")
            .show_when("mode", vec![json!("match_field")]);

        let keep_unmatched =
            ParamField::new("keep_unmatched", "Keep unmatched items", ParamKind::Boolean)
                .default_value(true)
                .help("Keep items that do not have a match in the other input.")
                .show_when("mode", vec![json!("position"), json!("match_field")]);

        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.merge",
                version: 1,
                name: "Merge",
                description: "Combines items from two inputs by appending, position, or a matching field.",
                group: NodeGroup::Logic,
                icon: "merge",
                inputs: vec![INPUT_A, INPUT_B],
                params: vec![mode, match_field, keep_unmatched],
                safe_to_repeat: true,
            },
        }
    }
}

fn merge_items(a: &Item, b: &Item) -> Item {
    let mut combined = a.json.clone();
    for (k, v) in &b.json {
        combined.insert(k.clone(), v.clone());
    }
    Item::new(combined)
}

/// Type-tagged key so `"1"` (string) never silently matches `1` (number).
fn match_key(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Bool(b) => Some(format!("b:{b}")),
        Value::Number(n) => Some(format!("n:{n}")),
        Value::String(s) => Some(format!("s:{s}")),
        other => serde_json::to_string(other).ok().map(|s| format!("j:{s}")),
    }
}

#[async_trait]
impl Node for MergeNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("append");
        match mode {
            "append" | "position" => {}
            "match_field" => {
                if let Some(field) = params.get("match_field").and_then(Value::as_str)
                    && let Some(issue) = validate_dot_path(field, "match_field")
                {
                    issues.push(issue);
                }
            }
            other => issues.push(ParamIssue::new(
                "mode",
                format!("Unknown mode {other:?}. Use append, position, or match_field."),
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
        let params = ctx.params(0).await?;
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("append");
        let keep_unmatched = params
            .get("keep_unmatched")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let a = input.remove(INPUT_A).unwrap_or_default();
        let b = input.remove(INPUT_B).unwrap_or_default();

        let merged = match mode {
            "append" => {
                let mut out = a;
                out.extend(b);
                out
            }
            "position" => {
                let max_len = a.len().max(b.len());
                let min_len = a.len().min(b.len());
                let limit = if keep_unmatched { max_len } else { min_len };
                let mut out = Vec::with_capacity(limit);
                for i in 0..limit {
                    match (a.get(i), b.get(i)) {
                        (Some(ia), Some(ib)) => out.push(merge_items(ia, ib)),
                        (Some(ia), None) => out.push(ia.clone()),
                        (None, Some(ib)) => out.push(ib.clone()),
                        (None, None) => {}
                    }
                }
                out
            }
            "match_field" => {
                let field = params
                    .get("match_field")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        NodeError::new(
                            "invalid_path",
                            "Enter a dot path for \"match_field\", such as \"id\".",
                        )
                    })?;
                let segments = parse_dot_path(field)?;

                let mut b_index: HashMap<String, Vec<usize>> = HashMap::new();
                for (idx, item) in b.iter().enumerate() {
                    if let Some(key) = get_by_path(&item.json, &segments).and_then(match_key) {
                        b_index.entry(key).or_default().push(idx);
                    }
                }

                let mut matched_b = HashSet::new();
                let mut out = Vec::new();
                for ia in &a {
                    let key = get_by_path(&ia.json, &segments).and_then(match_key);
                    if let Some(key) = key
                        && let Some(indices) = b_index.get(&key)
                    {
                        for &idx in indices {
                            matched_b.insert(idx);
                            out.push(merge_items(ia, &b[idx]));
                        }
                    } else if keep_unmatched {
                        out.push(ia.clone());
                    }
                }

                if keep_unmatched {
                    for (idx, ib) in b.into_iter().enumerate() {
                        if !matched_b.contains(&idx) {
                            out.push(ib);
                        }
                    }
                }
                out
            }
            other => {
                return Err(NodeError::new(
                    "invalid_mode",
                    format!("Unknown mode {other:?}. Use append, position, or match_field."),
                ));
            }
        };

        Ok(NodeOutcome::Output(PortMap::from([(
            MAIN_PORT.to_owned(),
            merged,
        )])))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(MergeNode::new());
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
        let node = MergeNode::new();
        insta::assert_json_snapshot!("merge_descriptor", node.descriptor());
    }

    #[tokio::test]
    async fn append_position_and_empty_inputs() {
        let node = MergeNode::new();
        let a = vec![item(json!({ "id": 1 })), item(json!({ "id": 2 }))];
        let b = vec![item(json!({ "extra": "x" }))];

        let ctx = FakeContext::builder(NodeSpec::new("m", "logic.merge"))
            .descriptor(node.descriptor())
            .build();
        let NodeOutcome::Output(ports) = node
            .execute(
                &ctx,
                PortMap::from([
                    (INPUT_A.to_owned(), a.clone()),
                    (INPUT_B.to_owned(), b.clone()),
                ]),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(ports[MAIN_PORT].len(), 3);

        // Unequal inputs with keep_unmatched = true
        let spec = NodeSpec::new("m", "logic.merge")
            .with_params(json!({ "mode": "position", "keep_unmatched": true }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .build();
        let NodeOutcome::Output(ports) = node
            .execute(
                &ctx,
                PortMap::from([
                    (INPUT_A.to_owned(), a.clone()),
                    (INPUT_B.to_owned(), b.clone()),
                ]),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(ports[MAIN_PORT].len(), 2);
        assert_eq!(
            Value::Object(ports[MAIN_PORT][0].json.clone()),
            json!({ "id": 1, "extra": "x" })
        );
        assert_eq!(
            Value::Object(ports[MAIN_PORT][1].json.clone()),
            json!({ "id": 2 })
        );

        // Unequal inputs with keep_unmatched = false
        let spec = NodeSpec::new("m", "logic.merge")
            .with_params(json!({ "mode": "position", "keep_unmatched": false }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .build();
        let NodeOutcome::Output(ports) = node
            .execute(
                &ctx,
                PortMap::from([(INPUT_A.to_owned(), a), (INPUT_B.to_owned(), b)]),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(ports[MAIN_PORT].len(), 1);

        // Both empty
        let ctx = FakeContext::builder(NodeSpec::new("m", "logic.merge"))
            .descriptor(node.descriptor())
            .build();
        assert_eq!(
            node.execute(&ctx, PortMap::new()).await.unwrap(),
            NodeOutcome::Output(PortMap::from([(MAIN_PORT.to_owned(), Vec::new())]))
        );
    }

    #[tokio::test]
    async fn match_field_strict_types_and_missing_keys() {
        let node = MergeNode::new();
        let a = vec![
            item(json!({ "id": 1, "name": "Ada" })),
            item(json!({ "id": "2", "name": "Grace" })),
            item(json!({ "name": "NoId" })),
        ];
        let b = vec![
            item(json!({ "id": 1, "role": "admin" })),
            item(json!({ "id": 2, "role": "mismatch_type" })),
            item(json!({ "id": 3, "role": "orphan" })),
        ];

        let spec = NodeSpec::new("m", "logic.merge").with_params(json!({
            "mode": "match_field",
            "match_field": "id",
            "keep_unmatched": true
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .build();
        let NodeOutcome::Output(ports) = node
            .execute(
                &ctx,
                PortMap::from([
                    (INPUT_A.to_owned(), a.clone()),
                    (INPUT_B.to_owned(), b.clone()),
                ]),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        // 1 matched, "2" != 2 (both kept), NoId kept, 3 kept => 5 total.
        assert_eq!(ports[MAIN_PORT].len(), 5);
        assert_eq!(
            Value::Object(ports[MAIN_PORT][0].json.clone()),
            json!({ "id": 1, "name": "Ada", "role": "admin" })
        );

        let drop_spec = NodeSpec::new("m", "logic.merge").with_params(json!({
            "mode": "match_field",
            "match_field": "id",
            "keep_unmatched": false
        }));
        let ctx = FakeContext::builder(drop_spec)
            .descriptor(node.descriptor())
            .build();
        let NodeOutcome::Output(ports) = node
            .execute(
                &ctx,
                PortMap::from([(INPUT_A.to_owned(), a), (INPUT_B.to_owned(), b)]),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(ports[MAIN_PORT].len(), 1);
    }

    #[tokio::test]
    async fn rejects_proto_match_field() {
        let node = MergeNode::new();
        assert!(
            !node
                .validate(&json!({
                    "mode": "match_field",
                    "match_field": "__proto__.id"
                }))
                .is_empty()
        );

        let spec = NodeSpec::new("m", "logic.merge").with_params(json!({
            "mode": "match_field",
            "match_field": "constructor"
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .build();
        assert_eq!(
            node.execute(&ctx, PortMap::new()).await.unwrap_err().code,
            "invalid_path"
        );
    }
}
