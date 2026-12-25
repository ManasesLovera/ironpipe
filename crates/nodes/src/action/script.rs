//! The `action.script` step.

use ironpipe_core::{
    Item, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, SelectOption,
};
use serde_json::Value;

const MODE_ALL: &str = "all";
const MODE_EACH: &str = "each";

/// Default code shown in the editor.
///
/// It runs once for all input items and returns a new array, so users have a working
/// starting point that shows the item shape.
const DEFAULT_CODE: &str = r#"// Runs once for all items. Return an object or an array of objects.
// In the mode "Once for each item", use $json and return one object.
return $items.map((item) => ({
  ...item,
  processed: true,
}));
"#;

const EXAMPLE_OBJECT: &str = "{ \"name\": $json.name }";
const EXAMPLE_ARRAY: &str = "[{ \"name\": $json.name }]";

/// The `action.script` step.
struct ScriptNode {
    descriptor: NodeDescriptor,
}

impl ScriptNode {
    fn new() -> Self {
        let params = vec![
            ParamField::new(
                "mode",
                "Mode",
                ParamKind::Select(vec![
                    SelectOption {
                        value: MODE_ALL,
                        label: "Once for all items",
                    },
                    SelectOption {
                        value: MODE_EACH,
                        label: "Once for each item",
                    },
                ]),
            )
            .required()
            .default_value(MODE_ALL)
            .help("Run the code once with every input item, or once for each item."),
            ParamField::new("code", "Code", ParamKind::Code)
                .required()
                .default_value(DEFAULT_CODE)
                .help(
                    "Return an object or an array of objects. Use $json, $items, $index, \
                     $steps, $run, $workflow, $vars, and $now. console.log writes to the step log.",
                ),
        ];
        Self {
            descriptor: NodeDescriptor {
                node_type: "action.script",
                version: 1,
                name: "JavaScript",
                description: "Transform item data with JavaScript.",
                group: NodeGroup::Action,
                icon: "code",
                inputs: vec![MAIN_PORT],
                params,
                safe_to_repeat: true,
            },
        }
    }
}

/// How the script runs against the input items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Once with every input item available as `$items`.
    All,
    /// Once per input item as `$json` and `$index`.
    Each,
}

fn parse_mode(params: &serde_json::Map<String, Value>) -> Result<Mode, NodeError> {
    match params.get("mode") {
        None | Some(Value::Null) => Ok(Mode::All),
        Some(Value::String(mode)) if mode == MODE_ALL => Ok(Mode::All),
        Some(Value::String(mode)) if mode == MODE_EACH => Ok(Mode::Each),
        Some(_) => Err(NodeError::new(
            "invalid_params",
            "Choose \"all\" to run once for all items or \"each\" to run once for each item.",
        )),
    }
}

fn parse_code(params: &serde_json::Map<String, Value>) -> Result<&str, NodeError> {
    match params.get("code") {
        None => Ok(DEFAULT_CODE),
        Some(Value::String(code)) => Ok(code),
        Some(_) => Err(NodeError::new(
            "invalid_params",
            "The code must be JavaScript text.",
        )),
    }
}

fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn invalid_top_level(value: &Value) -> NodeError {
    NodeError::new(
        "invalid_script_output",
        format!(
            "JavaScript must return an object or an array of objects, but it returned {}. \
             Return an object such as {EXAMPLE_OBJECT}, or an array such as {EXAMPLE_ARRAY}.",
            value_type(value)
        ),
    )
}

fn invalid_element(index: usize, value: &Value) -> NodeError {
    let kind = if matches!(value, Value::Array(_)) {
        "a nested array"
    } else {
        value_type(value)
    };
    NodeError::new(
        "invalid_script_output",
        format!(
            "JavaScript returned an array, but element {index} is {kind}. Every element must be \
             an object such as {EXAMPLE_OBJECT}. Return a flat array of objects such as \
             {EXAMPLE_ARRAY}."
        ),
    )
}

/// Turns an object or an array of objects into items.
fn wrap_output(value: Value) -> Result<Vec<Item>, NodeError> {
    match value {
        Value::Object(map) => Ok(vec![Item::new(map)]),
        Value::Array(values) => {
            let mut items = Vec::with_capacity(values.len());
            for (index, value) in values.into_iter().enumerate() {
                match value {
                    Value::Object(map) => items.push(Item::new(map)),
                    other => return Err(invalid_element(index, &other)),
                }
            }
            Ok(items)
        }
        other => Err(invalid_top_level(&other)),
    }
}

fn main_output(items: Vec<Item>) -> NodeOutcome {
    NodeOutcome::Output(PortMap::from([(MAIN_PORT.to_owned(), items)]))
}

#[ironpipe_core::async_trait]
impl Node for ScriptNode {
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
            Some(Value::String(mode)) if mode == MODE_ALL || mode == MODE_EACH => {}
            Some(_) => issues.push(ParamIssue::new(
                "mode",
                "Choose \"all\" to run once for all items or \"each\" to run once for each item.",
            )),
        }
        match object.get("code") {
            None | Some(Value::Null) | Some(Value::String(_)) => {}
            Some(_) => issues.push(ParamIssue::new("code", "The code must be JavaScript text.")),
        }
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![MAIN_PORT.to_owned()]
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let count: usize = input.values().map(Vec::len).sum();
        if count == 0 {
            return Ok(main_output(Vec::new()));
        }

        let params = ctx.params(0).await?;
        let Value::Object(params) = params else {
            return Err(NodeError::new(
                "invalid_params",
                "The step parameters must be an object.",
            ));
        };
        let mode = parse_mode(&params)?;
        let code = parse_code(&params)?;

        match mode {
            Mode::All => {
                // `run_script` adds the script's `console.log` lines to the step log.
                let value = ctx.run_script(code, None).await?;
                Ok(main_output(wrap_output(value)?))
            }
            Mode::Each => {
                let mut items = Vec::with_capacity(count);
                for index in 0..count {
                    let value = ctx.run_script(code, Some(index)).await?;
                    items.extend(wrap_output(value)?);
                }
                Ok(main_output(items))
            }
        }
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(ScriptNode::new());
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;
    use ironpipe_core::{
        LogEntry, LogLevel, NodeSpec, ParamKind, ScriptError, ScriptErrorKind, ScriptOutput,
        testkit::{FakeContext, FakeScriptEngine},
    };

    const SOURCE: &str = "return $json;";

    fn spec(params: Value) -> NodeSpec {
        NodeSpec::new("transform", "action.script").with_params(params)
    }

    fn item(value: Value) -> Item {
        serde_json::from_value(json!({ "json": value })).unwrap()
    }

    fn input(items: Vec<Item>) -> PortMap {
        PortMap::from([(MAIN_PORT.to_owned(), items)])
    }

    fn context(
        node: &ScriptNode,
        params: Value,
        items: &[Item],
        engine: impl ironpipe_core::ScriptEngine + 'static,
    ) -> FakeContext {
        FakeContext::builder(spec(params))
            .descriptor(node.descriptor())
            .script_engine(engine)
            .items(items.to_vec())
            .build()
    }

    fn items_of(outcome: NodeOutcome) -> Vec<Item> {
        match outcome {
            NodeOutcome::Output(mut ports) => ports.remove(MAIN_PORT).unwrap_or_default(),
            NodeOutcome::Suspend(_) => panic!("the script step does not suspend"),
        }
    }

    fn log(message: &str) -> LogEntry {
        LogEntry {
            level: LogLevel::Info,
            message: message.to_owned(),
        }
    }

    #[test]
    fn descriptor_documents_modes_default_code_and_outputs() {
        let mut registry = NodeRegistry::new();
        register(&mut registry);
        let node = registry.get("action.script", 1).unwrap();
        let descriptor = node.descriptor();
        assert_eq!(descriptor.name, "JavaScript");
        assert_eq!(descriptor.group, NodeGroup::Action);
        assert_eq!(descriptor.inputs, ["main"]);
        assert!(descriptor.safe_to_repeat);
        assert_eq!(node.outputs(&json!({})), ["main"]);

        let mode = descriptor.params.iter().find(|p| p.key == "mode").unwrap();
        assert_eq!(mode.default, json!("all"));
        let ParamKind::Select(options) = &mode.kind else {
            panic!("mode must be a select");
        };
        let values: Vec<&str> = options.iter().map(|o| o.value).collect();
        assert_eq!(values, ["all", "each"]);

        let code = descriptor.params.iter().find(|p| p.key == "code").unwrap();
        assert_eq!(code.kind, ParamKind::Code);
        // JavaScript may contain `{{`, so the code field must never resolve expressions.
        assert!(!code.expressions);
        let default = code.default.as_str().unwrap();
        assert!(default.contains("return"), "{default}");
        assert!(default.contains("$items"), "{default}");
    }

    #[tokio::test]
    async fn all_mode_runs_once_with_every_item_and_accepts_both_output_shapes() {
        let node = ScriptNode::new();
        let inputs = vec![item(json!({ "a": 1 })), item(json!({ "a": 2 }))];

        // One call returning an array.
        let engine =
            FakeScriptEngine::new().with_value("return $items;", json!([{ "a": 1 }, { "a": 2 }]));
        let ctx = context(
            &node,
            json!({ "mode": "all", "code": "return $items;" }),
            &inputs,
            engine,
        );
        let outcome = node.execute(&ctx, input(inputs.clone())).await.unwrap();
        assert_eq!(
            items_of(outcome),
            vec![item(json!({ "a": 1 })), item(json!({ "a": 2 }))]
        );

        // One call returning a single object.
        let engine =
            FakeScriptEngine::new().with_value("return { ok: true };", json!({ "ok": true }));
        let ctx = context(
            &node,
            json!({ "mode": "all", "code": "return { ok: true };" }),
            &inputs,
            engine,
        );
        let outcome = node.execute(&ctx, input(inputs)).await.unwrap();
        assert_eq!(items_of(outcome), vec![item(json!({ "ok": true }))]);
    }

    #[tokio::test]
    async fn all_mode_runs_the_script_exactly_once() {
        let node = ScriptNode::new();
        let inputs = vec![item(json!({ "a": 1 })), item(json!({ "a": 2 }))];
        let engine = FakeScriptEngine::new().with_result(
            "return { done: true };",
            Ok(ScriptOutput {
                value: json!({ "done": true }),
                logs: vec![log("ran")],
            }),
        );
        let ctx = context(
            &node,
            json!({ "mode": "all", "code": "return { done: true };" }),
            &inputs,
            engine,
        );
        let outcome = node.execute(&ctx, input(inputs)).await.unwrap();
        assert_eq!(items_of(outcome), vec![item(json!({ "done": true }))]);
        assert_eq!(ctx.logs(), vec![log("ran")]);
    }

    #[tokio::test]
    async fn each_mode_runs_per_item_in_order() {
        let node = ScriptNode::new();
        let inputs = vec![
            item(json!({ "n": 1 })),
            item(json!({ "n": 2 })),
            item(json!({ "n": 3 })),
        ];
        // The fake evaluates `$json` against the scope of the item index it receives.
        let engine = FakeScriptEngine::new();
        let ctx = context(
            &node,
            json!({ "mode": "each", "code": SOURCE }),
            &inputs,
            engine,
        );
        let outcome = node.execute(&ctx, input(inputs.clone())).await.unwrap();
        assert_eq!(items_of(outcome), inputs);
    }

    #[tokio::test]
    async fn each_mode_accepts_an_array_and_logs_each_run() {
        let node = ScriptNode::new();
        let inputs = vec![item(json!({ "n": 1 })), item(json!({ "n": 2 }))];
        let engine = FakeScriptEngine::new().with_result(
            SOURCE,
            Ok(ScriptOutput {
                value: json!([{ "twice": 1 }, { "twice": 2 }]),
                logs: vec![log("ran")],
            }),
        );
        let ctx = context(
            &node,
            json!({ "mode": "each", "code": SOURCE }),
            &inputs,
            engine,
        );
        let outcome = node.execute(&ctx, input(inputs)).await.unwrap();
        assert_eq!(
            items_of(outcome),
            vec![
                item(json!({ "twice": 1 })),
                item(json!({ "twice": 2 })),
                item(json!({ "twice": 1 })),
                item(json!({ "twice": 2 })),
            ]
        );
        assert_eq!(ctx.logs(), vec![log("ran"), log("ran")]);
    }

    #[tokio::test]
    async fn empty_input_returns_no_items_in_both_modes_without_running_code() {
        let node = ScriptNode::new();
        for mode in ["all", "each"] {
            // If the script ran, the fake would fail to evaluate this source.
            let ctx = context(
                &node,
                json!({ "mode": mode, "code": "throw new Error('must not run');" }),
                &[],
                FakeScriptEngine::new(),
            );
            let outcome = node.execute(&ctx, input(Vec::new())).await.unwrap();
            assert_eq!(items_of(outcome), Vec::<Item>::new(), "mode {mode}");
            assert!(ctx.logs().is_empty(), "mode {mode}");
        }
    }

    #[tokio::test]
    async fn an_empty_returned_array_produces_no_items() {
        let node = ScriptNode::new();
        let inputs = vec![item(json!({ "a": 1 })), item(json!({ "a": 2 }))];
        for (mode, count) in [("all", 1), ("each", 2)] {
            let engine = FakeScriptEngine::new().with_result(
                "return [];",
                Ok(ScriptOutput {
                    value: json!([]),
                    logs: vec![log("call")],
                }),
            );
            let ctx = context(
                &node,
                json!({ "mode": mode, "code": "return [];" }),
                &inputs,
                engine,
            );
            let outcome = node.execute(&ctx, input(inputs.clone())).await.unwrap();
            assert_eq!(items_of(outcome), Vec::<Item>::new(), "mode {mode}");
            assert_eq!(ctx.logs().len(), count, "mode {mode} calls");
        }
    }

    #[tokio::test]
    async fn invalid_return_values_name_the_received_type_and_an_example() {
        let node = ScriptNode::new();
        let inputs = vec![item(json!({ "a": 1 }))];
        let cases = [
            (json!(42), "a number", "number"),
            (json!("hello"), "a string", "string"),
            (Value::Null, "null", "null"),
            (json!(true), "a boolean", "boolean"),
            (json!([1, 2]), "a number", "number"),
            (json!([[{ "a": 1 }]]), "a nested array", "nested array"),
        ];
        for (value, type_text, label) in cases {
            for mode in ["all", "each"] {
                let engine = FakeScriptEngine::new().with_value(SOURCE, value.clone());
                let ctx = context(
                    &node,
                    json!({ "mode": mode, "code": SOURCE }),
                    &inputs,
                    engine,
                );
                let error = node.execute(&ctx, input(inputs.clone())).await.unwrap_err();
                assert_eq!(error.code, "invalid_script_output", "{label} in {mode}");
                assert!(
                    error.message.contains(type_text),
                    "{label} in {mode}: {}",
                    error.message
                );
                assert!(
                    error.message.contains("Return") && error.message.contains("\"name\""),
                    "{label} in {mode}: {}",
                    error.message
                );
                assert!(!error.retryable, "{label} in {mode}");
            }
        }
    }

    #[tokio::test]
    async fn script_errors_keep_their_line_number() {
        let node = ScriptNode::new();
        let inputs = vec![item(json!({ "a": 1 }))];
        for mode in ["all", "each"] {
            let engine = FakeScriptEngine::new().with_result(
                SOURCE,
                Err(ScriptError {
                    kind: ScriptErrorKind::Runtime,
                    message: "boom".into(),
                    line: Some(3),
                    column: Some(7),
                    logs: vec![log("before")],
                }),
            );
            let ctx = context(
                &node,
                json!({ "mode": mode, "code": SOURCE }),
                &inputs,
                engine,
            );
            let error = node.execute(&ctx, input(inputs.clone())).await.unwrap_err();
            assert_eq!(error.code, "script_runtime", "mode {mode}");
            assert!(error.message.contains("boom"), "mode {mode}");
            assert!(
                error.message.contains("line 3"),
                "mode {mode}: {}",
                error.message
            );
            let details = error.details.as_ref().unwrap();
            assert_eq!(details["line"], 3, "mode {mode}");
            assert_eq!(details["column"], 7, "mode {mode}");
            assert_eq!(ctx.logs(), vec![log("before")], "mode {mode}");
        }
    }

    #[tokio::test]
    async fn syntax_errors_keep_their_line_number() {
        let node = ScriptNode::new();
        let inputs = vec![item(json!({ "a": 1 }))];
        let engine = FakeScriptEngine::new().with_result(
            SOURCE,
            Err(ScriptError {
                kind: ScriptErrorKind::Syntax,
                message: "unexpected token".into(),
                line: Some(2),
                column: None,
                logs: Vec::new(),
            }),
        );
        let ctx = context(
            &node,
            json!({ "mode": "all", "code": SOURCE }),
            &inputs,
            engine,
        );
        let error = node.execute(&ctx, input(inputs)).await.unwrap_err();
        assert_eq!(error.code, "script_syntax");
        assert!(error.message.contains("line 2"), "{}", error.message);
    }

    #[tokio::test]
    async fn code_is_passed_through_without_expression_resolution() {
        let node = ScriptNode::new();
        let inputs = vec![item(json!({ "name": "Ana" }))];
        let code = "return { \"text\": \"{{ $json.name }}\" };";
        let engine =
            FakeScriptEngine::new().with_value(code, json!({ "text": "{{ $json.name }}" }));
        let ctx = context(
            &node,
            json!({ "mode": "all", "code": code }),
            &inputs,
            engine,
        );
        let outcome = node.execute(&ctx, input(inputs)).await.unwrap();
        assert_eq!(
            items_of(outcome),
            vec![item(json!({ "text": "{{ $json.name }}" }))]
        );
    }

    #[tokio::test]
    async fn default_script_and_mode_apply_when_parameters_are_absent() {
        let node = ScriptNode::new();
        let inputs = vec![item(json!({ "a": 1 })), item(json!({ "a": 2 }))];
        let engine = FakeScriptEngine::new().with_value(
            DEFAULT_CODE,
            json!([{ "a": 1, "processed": true }, { "a": 2, "processed": true }]),
        );
        let ctx = context(&node, json!({}), &inputs, engine);
        let outcome = node.execute(&ctx, input(inputs)).await.unwrap();
        assert_eq!(
            items_of(outcome),
            vec![
                item(json!({ "a": 1, "processed": true })),
                item(json!({ "a": 2, "processed": true })),
            ]
        );
    }

    #[tokio::test]
    async fn invalid_parameters_are_reported() {
        let node = ScriptNode::new();
        let inputs = vec![item(json!({ "a": 1 }))];

        let ctx = context(
            &node,
            json!({ "mode": "both", "code": SOURCE }),
            &inputs,
            FakeScriptEngine::new().with_value(SOURCE, json!({})),
        );
        let error = node.execute(&ctx, input(inputs.clone())).await.unwrap_err();
        assert_eq!(error.code, "invalid_params");
        assert!(error.message.contains("\"all\""));
        assert!(error.message.contains("\"each\""));

        let ctx = context(
            &node,
            json!({ "mode": "all", "code": 5 }),
            &inputs,
            FakeScriptEngine::new(),
        );
        let error = node.execute(&ctx, input(inputs)).await.unwrap_err();
        assert_eq!(error.code, "invalid_params");
        assert!(error.message.contains("JavaScript text"));
    }

    #[test]
    fn validate_checks_mode_and_code_types_without_panicking() {
        let node = ScriptNode::new();
        assert!(node.validate(&json!({})).is_empty());
        assert!(node.validate(&json!(null)).is_empty());
        assert!(node.validate(&json!([])).is_empty());
        assert!(
            node.validate(&json!({ "mode": "each", "code": "return {}; {{ x }}" }))
                .is_empty()
        );
        let issues = node.validate(&json!({ "mode": "both", "code": 3 }));
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].path, "mode");
        assert_eq!(issues[1].path, "code");
    }
}
