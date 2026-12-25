//! The `logic.merge` step.

use ironpipe_core::{
    Item, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use crate::conditions::values_equal;
use crate::logic::set::{get_path, parse_path};

const SECOND_PORT: &str = "second";

struct MergeNode {
    descriptor: NodeDescriptor,
}

impl MergeNode {
    fn new() -> Self {
        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.merge",
                version: 1,
                name: "Merge",
                description: "Combine items from the main and second inputs into one output.",
                group: NodeGroup::Logic,
                icon: "merge",
                inputs: vec![MAIN_PORT, SECOND_PORT],
                params: vec![
                    ParamField::new(
                        "mode",
                        "Combine using",
                        ParamKind::Select(vec![
                            SelectOption {
                                value: "append",
                                label: "Append",
                            },
                            SelectOption {
                                value: "position",
                                label: "Match by position",
                            },
                            SelectOption {
                                value: "matching",
                                label: "Match by field",
                            },
                        ]),
                    )
                    .default_value("append")
                    .help(
                        "Append keeps both lists in order. Match by position pairs items \
                         with the same index. Match by field pairs items with the same \
                         value in a field. When two items combine, the second input wins \
                         on fields with the same name.",
                    ),
                    ParamField::new("field", "Match field", ParamKind::Text)
                        .required()
                        .help(
                            "Dot path of the field to match, such as order_id. Items where \
                             the field is missing or null do not match and pass through \
                             unchanged.",
                        )
                        .show_when("mode", vec![json!("matching")]),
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
        None | Some(Value::Null) => Ok("append"),
        Some(Value::String(mode)) if mode == "append" => Ok("append"),
        Some(Value::String(mode)) if mode == "position" => Ok("position"),
        Some(Value::String(mode)) if mode == "matching" => Ok("matching"),
        Some(_) => Err(invalid_params(
            "Combine using must be append, position, or matching. Choose one in the step \
             settings.",
        )),
    }
}

fn combine(first: &Item, second: &Item) -> Item {
    let mut json = first.json.clone();
    for (key, value) in &second.json {
        json.insert(key.clone(), value.clone());
    }
    Item::new(json)
}

fn by_position(main: Vec<Item>, second: Vec<Item>) -> Vec<Item> {
    let mut second = second.into_iter();
    let mut out = Vec::with_capacity(main.len().max(second.len()));
    for item in main {
        match second.next() {
            Some(other) => out.push(combine(&item, &other)),
            None => out.push(item),
        }
    }
    out.extend(second);
    out
}

fn by_field(main: Vec<Item>, second: Vec<Item>, segments: &[String]) -> Vec<Item> {
    let mut used = vec![false; second.len()];
    let mut out = Vec::new();
    for item in main {
        let key = get_path(&item.json, segments);
        let Some(key) = key.filter(|value| !value.is_null()) else {
            out.push(item);
            continue;
        };
        let mut matched = false;
        for (index, other) in second.iter().enumerate() {
            let Some(other_key) = get_path(&other.json, segments) else {
                continue;
            };
            if other_key.is_null() || !values_equal(key, other_key) {
                continue;
            }
            used[index] = true;
            matched = true;
            out.push(combine(&item, other));
        }
        if !matched {
            out.push(item);
        }
    }
    for (index, item) in second.into_iter().enumerate() {
        if !used[index] {
            out.push(item);
        }
    }
    out
}

#[async_trait]
impl Node for MergeNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let Some(object) = params.as_object() else {
            return issues;
        };
        let mode = match object.get("mode") {
            None | Some(Value::Null) => "append",
            Some(Value::String(mode))
                if matches!(mode.as_str(), "append" | "position" | "matching") =>
            {
                mode.as_str()
            }
            Some(_) => {
                issues.push(ParamIssue::new(
                    "mode",
                    "Choose append, position, or matching.",
                ));
                return issues;
            }
        };
        if mode == "matching" {
            match object.get("field") {
                None | Some(Value::Null) => {}
                Some(Value::String(raw)) => {
                    if !raw.trim().is_empty()
                        && let Err(message) = parse_path(raw)
                    {
                        issues.push(ParamIssue::new("field", message));
                    }
                }
                Some(_) => issues.push(ParamIssue::new(
                    "field",
                    "The match field must be text, such as order_id.",
                )),
            }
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
        let params = ctx.params(0).await?;
        let mode = parse_mode(&params)?;
        let mut input = input;
        let main = input.remove(MAIN_PORT).unwrap_or_default();
        let second = input.remove(SECOND_PORT).unwrap_or_default();
        let items = match mode {
            "append" => {
                let mut items = main;
                items.extend(second);
                items
            }
            "position" => by_position(main, second),
            "matching" => {
                let field = match params.get("field") {
                    Some(Value::String(field)) if !field.trim().is_empty() => field.as_str(),
                    _ => {
                        return Err(invalid_params(
                            "Enter the field to match on, such as order_id.",
                        ));
                    }
                };
                let segments = parse_path(field)
                    .map_err(|message| invalid_params(format!("Match field: {message}")))?;
                by_field(main, second, &segments)
            }
            other => {
                return Err(invalid_params(format!(
                    "Unknown Merge mode {other:?}. Choose append, position, or matching."
                )));
            }
        };
        let mut output = PortMap::new();
        output.insert(MAIN_PORT.into(), items);
        Ok(NodeOutcome::Output(output))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(MergeNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::{Value, json};

    use super::*;

    fn node() -> MergeNode {
        MergeNode::new()
    }

    fn spec(params: Value) -> NodeSpec {
        NodeSpec::new("join", "logic.merge").with_params(params)
    }

    fn item(value: Value) -> Item {
        match value {
            Value::Object(map) => Item::new(map),
            _ => panic!("item must be an object"),
        }
    }

    async fn run(
        node: &MergeNode,
        params: Value,
        main: Vec<Item>,
        second: Vec<Item>,
    ) -> Result<Vec<Item>, NodeError> {
        let ctx = FakeContext::builder(spec(params))
            .descriptor(node.descriptor())
            .build();
        let mut input = PortMap::new();
        input.insert(MAIN_PORT.into(), main);
        input.insert(SECOND_PORT.into(), second);
        match node.execute(&ctx, input).await? {
            NodeOutcome::Output(out) => Ok(out.get(MAIN_PORT).cloned().unwrap_or_default()),
            NodeOutcome::Suspend(_) => panic!("merge does not suspend"),
        }
    }

    #[tokio::test]
    async fn append_keeps_order() {
        let node = node();
        let out = run(
            &node,
            json!({"mode": "append"}),
            vec![item(json!({"a": 1}))],
            vec![item(json!({"b": 2}))],
        )
        .await
        .expect("run");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].json["a"], json!(1));
        assert_eq!(out[1].json["b"], json!(2));
    }

    #[tokio::test]
    async fn position_pairs_and_passes_leftovers_through() {
        let node = node();
        let out = run(
            &node,
            json!({"mode": "position"}),
            vec![
                item(json!({"a": 1, "shared": "first"})),
                item(json!({"a": 2})),
            ],
            vec![item(json!({"b": 1, "shared": "second"}))],
        )
        .await
        .expect("run");
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0].json,
            match json!({"a": 1, "b": 1, "shared": "second"}) {
                Value::Object(map) => map,
                _ => panic!("json object"),
            }
        );
        assert_eq!(out[1].json["a"], json!(2));
    }

    #[tokio::test]
    async fn matching_is_an_outer_join_with_strict_types() {
        let node = node();
        let params = json!({"mode": "matching", "field": "order_id"});
        let out = run(
            &node,
            params,
            vec![
                item(json!({"order_id": 1, "name": "Ana"})),
                item(json!({"order_id": "2", "name": "Luis"})),
            ],
            vec![
                item(json!({"order_id": 1, "total": 10})),
                item(json!({"order_id": 2, "total": 20})),
                item(json!({})),
            ],
        )
        .await
        .expect("run");
        // order 1 matches; "2" and 2 do not; the item without a field passes through.
        assert_eq!(out.len(), 4);
        assert_eq!(out[0].json["name"], json!("Ana"));
        assert_eq!(out[0].json["total"], json!(10));
        assert_eq!(out[1].json["name"], json!("Luis"));
        assert_eq!(out[2].json["order_id"], json!(2));
        assert!(out[3].json.is_empty());
    }

    #[tokio::test]
    async fn matching_supports_nested_paths_and_many_matches() {
        let node = node();
        let params = json!({"mode": "matching", "field": "customer.id"});
        let out = run(
            &node,
            params,
            vec![item(json!({"customer": {"id": 7}, "a": 1}))],
            vec![
                item(json!({"customer": {"id": 7}, "b": 1})),
                item(json!({"customer": {"id": 7}, "b": 2})),
            ],
        )
        .await
        .expect("run");
        assert_eq!(out.len(), 2);
        assert_eq!(out[1].json["b"], json!(2));
    }

    #[tokio::test]
    async fn empty_inputs_and_missing_ports() {
        let node = node();
        let out = run(&node, json!({"mode": "append"}), Vec::new(), Vec::new())
            .await
            .expect("run");
        assert!(out.is_empty());
        let out = run(
            &node,
            json!({"mode": "position"}),
            Vec::new(),
            vec![item(json!({"x": 1}))],
        )
        .await
        .expect("run");
        assert_eq!(out.len(), 1);
        let out = run(
            &node,
            json!({"mode": "matching", "field": "id"}),
            vec![item(json!({"id": 1}))],
            Vec::new(),
        )
        .await
        .expect("run");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].json["id"], json!(1));
        let out = run(
            &node,
            json!({"mode": "matching", "field": "id"}),
            vec![item(json!({"id": null})), item(json!({}))],
            vec![item(json!({"id": null}))],
        )
        .await
        .expect("run");
        assert_eq!(out.len(), 3);
    }

    #[tokio::test]
    async fn wrong_params_are_reported() {
        let node = node();
        let error = run(&node, json!({"mode": "nope"}), Vec::new(), Vec::new())
            .await
            .unwrap_err();
        assert_eq!(error.code, "invalid_params");
        let error = run(
            &node,
            json!({"mode": "matching"}),
            vec![item(json!({"id": 1}))],
            Vec::new(),
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("Enter the field"));
        let error = run(
            &node,
            json!({"mode": "matching", "field": "__proto__"}),
            vec![item(json!({"id": 1}))],
            Vec::new(),
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("not allowed"));
    }

    #[test]
    fn validation_and_outputs() {
        let node = node();
        assert_eq!(node.outputs(&json!({})), [MAIN_PORT]);
        assert_eq!(node.descriptor().inputs, [MAIN_PORT, SECOND_PORT]);
        let issues = node.validate(&json!({"mode": "nope"}));
        assert_eq!(issues[0].path, "mode");
        let issues = node.validate(&json!({"mode": "matching", "field": "a..b"}));
        assert_eq!(issues[0].path, "field");
        assert!(
            node.validate(&json!({"mode": "matching", "field": "order_id"}))
                .is_empty()
        );
        assert!(
            node.validate(&json!({"mode": "append", "field": 5}))
                .is_empty()
        );
        let mut registry = NodeRegistry::new();
        register(&mut registry);
    }
}
