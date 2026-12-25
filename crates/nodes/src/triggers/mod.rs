//! Trigger steps. They pass their start items through.

mod chat;
mod error;
mod form;
mod manual;
mod schedule;
mod telegram;
mod webhook;
mod workflow_call;

use base64::Engine as _;
use ironpipe_core::{
    MAIN_PORT, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap,
};
use serde_json::Value;

/// Builds a trigger descriptor.
pub(crate) fn trigger_descriptor(
    node_type: &'static str,
    name: &'static str,
    description: &'static str,
    icon: &'static str,
    params: Vec<ParamField>,
) -> NodeDescriptor {
    NodeDescriptor {
        node_type,
        version: 1,
        name,
        description,
        group: NodeGroup::Trigger,
        icon,
        inputs: Vec::new(),
        params,
        safe_to_repeat: true,
    }
}

/// Returns a random URL-safe path segment with 144 bits of entropy, for new triggers.
///
/// Trigger paths are required parameters without a fixed default, so the editor and the
/// server use this to fill a new trigger with a value that is hard to guess.
#[allow(dead_code)] // Used by the server through lib.rs once it re-exports this module.
#[must_use]
pub fn random_path() -> String {
    let mut bytes = [0u8; 18];
    rand::fill(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Passes the trigger's start items through on `main`.
pub(crate) fn passthrough(input: PortMap) -> Result<NodeOutcome, NodeError> {
    let mut output = PortMap::new();
    output.insert(
        MAIN_PORT.to_owned(),
        input.into_values().flatten().collect(),
    );
    Ok(NodeOutcome::Output(output))
}

/// The `path` field shared by webhook, form, and chat triggers.
pub(crate) fn path_field(help: &'static str) -> ParamField {
    ParamField::new("path", "Path", ParamKind::Text)
        .required()
        .help(help)
}

const MAX_PATH_LEN: usize = 128;

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_LEN
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Checks the `path` parameter of a trigger.
pub(crate) fn check_path(params: &Value, issues: &mut Vec<ParamIssue>) {
    match params.get("path") {
        None | Some(Value::Null) => {}
        Some(Value::String(path)) => {
            if path.trim().is_empty() {
                // The core validator reports blank required fields.
                return;
            }
            if !valid_path(path) {
                issues.push(ParamIssue::new(
                    "path",
                    "Use letters, digits, hyphens, and underscores only, with no slashes or \
                     spaces, up to 128 characters.",
                ));
            }
        }
        Some(_) => issues.push(ParamIssue::new(
            "path",
            "The path must be text, such as my-webhook.",
        )),
    }
}

/// Checks that a select parameter, when set, holds one of its allowed values.
pub(crate) fn check_choice(
    params: &Value,
    key: &str,
    allowed: &[&str],
    issues: &mut Vec<ParamIssue>,
) {
    match params.get(key) {
        None | Some(Value::Null) => {}
        Some(Value::String(value)) if allowed.contains(&value.as_str()) => {}
        Some(_) => issues.push(ParamIssue::new(
            key,
            format!("Choose one of: {}.", allowed.join(", ")),
        )),
    }
}

/// Checks that a text parameter, when set, is text.
pub(crate) fn check_string(params: &Value, key: &str, message: &str, issues: &mut Vec<ParamIssue>) {
    match params.get(key) {
        None | Some(Value::Null) | Some(Value::String(_)) => {}
        Some(_) => issues.push(ParamIssue::new(key, message)),
    }
}

/// Checks that a boolean parameter, when set, is a boolean.
pub(crate) fn check_bool(params: &Value, key: &str, issues: &mut Vec<ParamIssue>) {
    match params.get(key) {
        None | Some(Value::Null) | Some(Value::Bool(_)) => {}
        Some(_) => issues.push(ParamIssue::new(key, "This setting must be true or false.")),
    }
}

pub(crate) fn register(registry: &mut NodeRegistry) {
    chat::register(registry);
    error::register(registry);
    form::register(registry);
    manual::register(registry);
    schedule::register(registry);
    telegram::register(registry);
    webhook::register(registry);
    workflow_call::register(registry);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_paths_are_usable_and_unique() {
        let first = random_path();
        let second = random_path();
        assert!(
            first.len() >= 22,
            "random path must carry at least 128 bits"
        );
        assert!(valid_path(&first));
        assert_ne!(first, second);
    }

    #[test]
    fn descriptor_snapshots() {
        let mut registry = NodeRegistry::new();
        register(&mut registry);
        crate::logic::filter::register(&mut registry);
        crate::logic::if_::register(&mut registry);
        crate::logic::merge::register(&mut registry);
        crate::logic::set::register(&mut registry);
        crate::logic::stop::register(&mut registry);
        crate::logic::switch::register(&mut registry);
        let descriptors: Vec<_> = registry.descriptors().collect();
        insta::assert_json_snapshot!("descriptors", descriptors);
    }
}
