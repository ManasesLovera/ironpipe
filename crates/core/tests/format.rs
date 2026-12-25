//! The workflow file format.
#![cfg(feature = "testkit")]

use ironpipe_core::{
    Backoff, NodeGroup, NodeRegistry, OnError, SaveRuns, Workflow, testkit::StubNode, validate,
};
use proptest::prelude::*;
use serde_json::{Value, json};

const EXAMPLE: &str = include_str!("fixtures/example.json");

fn registry() -> NodeRegistry {
    let mut registry = NodeRegistry::new();
    registry.register(StubNode::new("trigger.chat", NodeGroup::Trigger));
    registry.register(StubNode::new("logic.if", NodeGroup::Logic).with_outputs(&["true", "false"]));
    registry
}

#[test]
fn the_architecture_example_parses_and_round_trips() {
    let workflow = Workflow::from_json(EXAMPLE).unwrap();
    assert_eq!(workflow.settings.save_runs, SaveRuns::All);
    assert_eq!(workflow.edges[0].output, "main");
    // Omitted step settings equal the ones written on the second step.
    let (short, full) = (&workflow.nodes[0], &workflow.nodes[1]);
    assert_eq!(
        (short.on_error, short.retry, short.timeout_ms),
        (full.on_error, full.retry, full.timeout_ms)
    );
    assert_eq!(
        (full.on_error, full.retry.backoff, full.retry.delay_ms),
        (OnError::Stop, Backoff::Fixed, 1000)
    );

    let written = serde_json::to_string(&workflow).unwrap();
    assert_eq!(Workflow::from_json(&written).unwrap(), workflow);
    // Nothing from the source is lost or changed.
    let source: Value = serde_json::from_str(EXAMPLE).unwrap();
    assert_contains(&serde_json::to_value(&workflow).unwrap(), &source);

    let report = validate(&workflow, &registry());
    assert!(report.is_ok() && report.warnings.is_empty(), "{report:?}");
}

fn assert_contains(full: &Value, part: &Value) {
    match part {
        Value::Object(map) => {
            for (key, value) in map {
                assert_contains(&full[key], value);
            }
        }
        Value::Array(list) => {
            assert_eq!(full.as_array().map(Vec::len), Some(list.len()));
            for (i, value) in list.iter().enumerate() {
                assert_contains(&full[i], value);
            }
        }
        Value::Number(n) => assert_eq!(full.as_f64(), n.as_f64()),
        other => assert_eq!(full, other),
    }
}

#[test]
fn unknown_fields_are_rejected_with_their_path() {
    for (pointer, path) in [
        ("", "extra"),
        ("/settings", "settings.extra"),
        ("/nodes/1", "nodes[1].extra"),
        ("/nodes/1/retry", "nodes[1].retry.extra"),
        ("/nodes/0/position", "nodes[0].position.extra"),
        ("/edges/0", "edges[0].extra"),
    ] {
        let mut value: Value = serde_json::from_str(EXAMPLE).unwrap();
        value.pointer_mut(pointer).unwrap()["extra"] = json!(1);
        for error in [
            Workflow::from_json(&value.to_string()).unwrap_err(),
            Workflow::from_value(value).unwrap_err(),
        ] {
            assert_eq!(error.path, path);
            assert!(error.message.contains("unknown field"), "{error}");
        }
    }
}

#[test]
fn wrong_types_and_trailing_text_are_rejected() {
    let mut value: Value = serde_json::from_str(EXAMPLE).unwrap();
    value["nodes"][1]["retry"]["max_attempts"] = json!("many");
    let error = Workflow::from_value(value).unwrap_err();
    assert_eq!(error.path, "nodes[1].retry.max_attempts");
    assert!(Workflow::from_json(&format!("{EXAMPLE} x")).is_err());
}

fn json_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        "\\PC{0,12}".prop_map(Value::from),
    ];
    leaf.prop_recursive(4, 40, 6, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            proptest::collection::btree_map("[a-z_]{0,8}", inner, 0..6)
                .prop_map(|map| Value::Object(map.into_iter().collect())),
        ]
    })
}

proptest! {
    #[test]
    fn random_text_never_panics(text in "\\PC{0,200}") {
        let _ = Workflow::from_json(&text);
    }

    #[test]
    fn damaged_workflows_never_panic(
        replacement in json_value(),
        target in proptest::sample::select(vec![
            "", "/format", "/name", "/settings", "/settings/timezone", "/nodes",
            "/nodes/0", "/nodes/0/id", "/nodes/0/type", "/nodes/1/params",
            "/nodes/1/retry", "/edges", "/edges/0/from", "/edges/0/output",
        ]),
    ) {
        let mut value: Value = serde_json::from_str(EXAMPLE).unwrap();
        *value.pointer_mut(target).unwrap() = replacement;
        if let Ok(workflow) = Workflow::from_value(value) {
            let _ = validate(&workflow, &registry());
        }
    }
}
