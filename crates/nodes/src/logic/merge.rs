//! The `logic.merge` step.

use std::{collections::HashMap, sync::LazyLock};

use ironpipe_core::{
    Item, JsonMap, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use crate::conditions::{parse_dot_path, validate_dot_path, value_type_name};

const INPUT_A: &str = "input_a";
const INPUT_B: &str = "input_b";

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "logic.merge",
    version: 1,
    name: "Merge",
    description: "Combines items from two inputs.",
    group: NodeGroup::Logic,
    icon: "merge",
    inputs: vec![INPUT_A, INPUT_B],
    params: vec![
        ParamField::new(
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
        .default_value("append"),
        ParamField::new("match_field", "Matching field", ParamKind::Text)
            .required()
            .once()
            .help("Dot path of the field to match across both inputs, such as id or user.id.")
            .show_when("mode", vec![json!("match_field")]),
        ParamField::new("keep_unmatched", "Keep unmatched items", ParamKind::Boolean)
            .default_value(false)
            .help("Include items from either input that have no match in the other input.")
            .show_when("mode", vec![json!("match_field")]),
    ],
    safe_to_repeat: true,
});

struct MergeNode;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum MatchKey {
    Bool(bool),
    Number(u64),
    String(String),
}

impl MatchKey {
    fn from_value(value: &Value, field: &str) -> Result<Option<Self>, NodeError> {
        match value {
            Value::Null => Ok(None),
            Value::Bool(b) => Ok(Some(Self::Bool(*b))),
            Value::Number(n) => {
                let f = n.as_f64().ok_or_else(|| {
                    NodeError::new(
                        "type_mismatch",
                        format!("Match field {field:?} contains a number that cannot be compared."),
                    )
                })?;
                if !f.is_finite() {
                    return Err(NodeError::new(
                        "type_mismatch",
                        format!("Match field {field:?} contains a non-finite number."),
                    ));
                }
                let normalized = if f == 0.0 { 0.0_f64 } else { f };
                Ok(Some(Self::Number(normalized.to_bits())))
            }
            Value::String(s) => Ok(Some(Self::String(s.clone()))),
            other => Err(NodeError::new(
                "type_mismatch",
                format!(
                    "Match field {field:?} cannot be matched on {} values. \
                     Use a string, number, or boolean field.",
                    value_type_name(other)
                ),
            )),
        }
    }
}

fn get_at_path<'a>(root: &'a JsonMap, segments: &[&str]) -> Option<&'a Value> {
    let (first, rest) = segments.split_first()?;
    let mut current = root.get(*first)?;
    for segment in rest {
        current = current.as_object()?.get(*segment)?;
    }
    Some(current)
}

fn merge_json(a: &JsonMap, b: &JsonMap) -> JsonMap {
    let mut out = a.clone();
    for (k, v) in b {
        out.insert(k.clone(), v.clone());
    }
    out
}

#[async_trait]
impl Node for MergeNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("append");
        if !matches!(mode, "append" | "position" | "match_field") {
            issues.push(ParamIssue::new(
                "mode",
                format!(
                    "Invalid mode {mode:?}. Choose \"append\", \"position\", or \"match_field\"."
                ),
            ));
        }
        if mode == "match_field"
            && let Some(field) = params.get("match_field").and_then(Value::as_str)
            && !field.trim().is_empty()
            && let Some(issue) = validate_dot_path(field, "match_field".to_owned())
        {
            issues.push(issue);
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
        let resolved = ctx.params(0).await?;
        let params = resolved.as_object().ok_or_else(|| {
            NodeError::new(
                "invalid_params",
                format!(
                    "Merge parameters must be an object, got {}.",
                    value_type_name(&resolved)
                ),
            )
        })?;
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("append");

        let a = input.remove(INPUT_A).unwrap_or_default();
        let b = input.remove(INPUT_B).unwrap_or_default();

        let out = match mode {
            "append" => {
                let mut combined = Vec::with_capacity(a.len() + b.len());
                combined.extend(a);
                combined.extend(b);
                combined
            }
            "position" => {
                let len = a.len().max(b.len());
                let mut combined = Vec::with_capacity(len);
                for i in 0..len {
                    match (a.get(i), b.get(i)) {
                        (Some(ia), Some(ib)) => {
                            combined.push(Item::new(merge_json(&ia.json, &ib.json)))
                        }
                        (Some(ia), None) => combined.push(ia.clone()),
                        (None, Some(ib)) => combined.push(ib.clone()),
                        (None, None) => {}
                    }
                }
                combined
            }
            "match_field" => {
                let field = params
                    .get("match_field")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        NodeError::new(
                            "invalid_params",
                            "Enter a matching field path for match_field mode.",
                        )
                    })?;
                let segments = parse_dot_path(field)?;
                let keep_unmatched = match params.get("keep_unmatched") {
                    Some(Value::Bool(flag)) => *flag,
                    None => false,
                    Some(other) => {
                        return Err(NodeError::new(
                            "type_mismatch",
                            format!(
                                "keep_unmatched must be a boolean, got {}.",
                                value_type_name(other)
                            ),
                        ));
                    }
                };

                let mut index_b: HashMap<MatchKey, Vec<usize>> = HashMap::new();
                for (bi, ib) in b.iter().enumerate() {
                    if let Some(val) = get_at_path(&ib.json, &segments)
                        && let Some(key) = MatchKey::from_value(val, field)?
                    {
                        index_b.entry(key).or_default().push(bi);
                    }
                }

                let mut b_matched = vec![false; b.len()];
                let mut combined = Vec::new();
                for ia in &a {
                    let key = get_at_path(&ia.json, &segments)
                        .map(|val| MatchKey::from_value(val, field))
                        .transpose()?
                        .flatten();
                    if let Some(key) = key
                        && let Some(matches) = index_b.get(&key)
                    {
                        for &bi in matches {
                            b_matched[bi] = true;
                            combined.push(Item::new(merge_json(&ia.json, &b[bi].json)));
                        }
                    } else if keep_unmatched {
                        combined.push(ia.clone());
                    }
                }

                if keep_unmatched {
                    for (bi, ib) in b.into_iter().enumerate() {
                        if !b_matched[bi] {
                            combined.push(ib);
                        }
                    }
                }
                combined
            }
            other => {
                return Err(NodeError::new(
                    "invalid_params",
                    format!(
                        "Unknown Merge mode {other:?}. Use \"append\", \"position\", or \"match_field\"."
                    ),
                ));
            }
        };

        Ok(NodeOutcome::Output(PortMap::from([(
            MAIN_PORT.to_owned(),
            out,
        )])))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(MergeNode);
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{NodeSpec, testkit::FakeContext};
    use serde_json::json;

    use super::*;

    fn item(value: Value) -> Item {
        Item::new(value.as_object().unwrap().clone())
    }

    async fn run(params: Value, a: Vec<Item>, b: Vec<Item>) -> Result<PortMap, NodeError> {
        let spec = NodeSpec::new("m", "logic.merge").with_params(params);
        let ctx = FakeContext::builder(spec)
            .descriptor(&DESCRIPTOR)
            .items(a.clone())
            .build();
        let input = PortMap::from([(INPUT_A.to_owned(), a), (INPUT_B.to_owned(), b)]);
        match MergeNode.execute(&ctx, input).await? {
            NodeOutcome::Output(map) => Ok(map),
            NodeOutcome::Suspend(_) => panic!("unexpected suspend"),
        }
    }

    #[tokio::test]
    async fn append_handles_normal_and_empty_inputs() {
        let out = run(
            json!({ "mode": "append" }),
            vec![item(json!({ "id": 1 }))],
            vec![item(json!({ "id": 2 }))],
        )
        .await
        .unwrap();
        assert_eq!(out[MAIN_PORT].len(), 2);

        let empty = run(json!({ "mode": "append" }), vec![], vec![])
            .await
            .unwrap();
        assert!(empty[MAIN_PORT].is_empty());
    }

    #[tokio::test]
    async fn position_handles_unequal_lengths() {
        let out = run(
            json!({ "mode": "position" }),
            vec![item(json!({ "a": 1 })), item(json!({ "a": 2 }))],
            vec![item(json!({ "b": 10 }))],
        )
        .await
        .unwrap();
        assert_eq!(out[MAIN_PORT].len(), 2);
        assert_eq!(
            Value::Object(out[MAIN_PORT][0].json.clone()),
            json!({ "a": 1, "b": 10 })
        );
        assert_eq!(
            Value::Object(out[MAIN_PORT][1].json.clone()),
            json!({ "a": 2 })
        );
    }

    #[tokio::test]
    async fn match_field_does_not_coerce_types_and_supports_keep_unmatched() {
        let a = vec![
            item(json!({ "id": 1, "name": "Ada" })),
            item(json!({ "id": "2", "name": "Grace" })),
            item(json!({ "name": "NoId" })),
        ];
        let b = vec![
            item(json!({ "id": 1.0, "role": "eng" })),
            item(json!({ "id": 2, "role": "math" })),
        ];
        let out = run(
            json!({ "mode": "match_field", "match_field": "id", "keep_unmatched": false }),
            a.clone(),
            b.clone(),
        )
        .await
        .unwrap();
        assert_eq!(out[MAIN_PORT].len(), 1);
        assert_eq!(out[MAIN_PORT][0].json["name"], "Ada");
        assert_eq!(out[MAIN_PORT][0].json["role"], "eng");

        let kept = run(
            json!({ "mode": "match_field", "match_field": "id", "keep_unmatched": true }),
            a,
            b,
        )
        .await
        .unwrap();
        assert_eq!(kept[MAIN_PORT].len(), 4);
    }

    #[tokio::test]
    async fn match_field_rejects_object_key_and_forbidden_path() {
        let err = run(
            json!({ "mode": "match_field", "match_field": "id" }),
            vec![item(json!({ "id": { "nested": 1 } }))],
            vec![],
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "type_mismatch");

        let err = run(
            json!({ "mode": "match_field", "match_field": "__proto__" }),
            vec![],
            vec![],
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "forbidden_path");
    }
}
