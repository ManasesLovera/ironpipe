//! Fuzz the workflow file parser and semantic validation.

#![no_main]

use std::sync::LazyLock;

use ironpipe_core::{NodeRegistry, Workflow, validate};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

static REGISTRY: LazyLock<NodeRegistry> = LazyLock::new(|| {
    let mut registry = NodeRegistry::new();
    ironpipe_nodes::register(&mut registry);
    ironpipe_ai::register(&mut registry);
    registry
});

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        if let Ok(workflow) = Workflow::from_json(text) {
            let _ = validate(&workflow, &REGISTRY);
            let _ = serde_json::to_string(&workflow);
        }
    }
    if let Ok(value) = serde_json::from_slice::<Value>(data) {
        if let Ok(workflow) = Workflow::from_value(value) {
            let _ = validate(&workflow, &REGISTRY);
        }
    }
});
