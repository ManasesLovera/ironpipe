//! Trigger steps. They pass their start items through.

mod chat;
mod error;
mod form;
mod manual;
mod schedule;
mod telegram;
mod webhook;
mod workflow_call;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ironpipe_core::{
    MAIN_PORT, NodeDescriptor, NodeGroup, NodeOutcome, NodeRegistry, ParamField, ParamIssue,
    ParamKind, PortMap,
};

/// Generates a random, URL-safe trigger path with 192 bits of entropy.
///
/// The server should call this when creating a trigger node whose `path` is empty,
/// because a descriptor's fixed `default` cannot produce a random value.
#[allow(dead_code)] // Re-export via `pub use triggers::random_trigger_path;` in `lib.rs`.
#[must_use]
pub fn random_trigger_path() -> String {
    let bytes: [u8; 24] = rand::random();
    URL_SAFE_NO_PAD.encode(bytes)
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

pub(crate) fn trigger_path_field() -> ParamField {
    ParamField::new("path", "Path", ParamKind::Text)
        .required()
        .help(
            "URL segment for this trigger. Use a random, hard-to-guess value \
             (at least 128 bits of entropy).",
        )
}

pub(crate) fn validate_trigger_path(params: &serde_json::Value) -> Vec<ParamIssue> {
    let Some(path) = params.get("path").and_then(serde_json::Value::as_str) else {
        return Vec::new();
    };
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('/') || trimmed.ends_with('/') {
        return vec![ParamIssue::new(
            "path",
            "Remove the leading or trailing slash from the path.",
        )];
    }
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return vec![ParamIssue::new(
                "path",
                "Use non-empty path segments without \".\" or \"..\".",
            )];
        }
        if !segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
        {
            return vec![ParamIssue::new(
                "path",
                "Use only letters, digits, hyphens, underscores, dots, tildes, and slashes.",
            )];
        }
    }
    Vec::new()
}

pub(crate) fn pass_through(mut input: PortMap) -> NodeOutcome {
    let items = input.remove(MAIN_PORT).unwrap_or_default();
    let mut output = PortMap::new();
    output.insert(MAIN_PORT.to_owned(), items);
    NodeOutcome::Output(output)
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeContext, NodeRegistry, NodeSpec, testkit::FakeContext};
    use serde_json::json;

    use super::*;

    fn registry() -> NodeRegistry {
        let mut reg = NodeRegistry::new();
        register(&mut reg);
        reg
    }

    #[test]
    fn random_path_has_at_least_128_bits_and_varies() {
        let a = random_trigger_path();
        let b = random_trigger_path();
        assert_ne!(a, b);
        assert!(a.len() >= 22); // 16 bytes base64url = 22 chars; 24 bytes = 32 chars
        assert!(
            a.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        );
    }

    #[test]
    fn trigger_descriptor_snapshots() {
        let reg = registry();
        let descriptors: Vec<_> = reg.descriptors().collect();
        insta::assert_json_snapshot!("trigger_descriptors", descriptors);
    }

    #[tokio::test]
    async fn triggers_pass_start_items_through() {
        let reg = registry();
        let item = Item::new(json!({ "hello": "world" }).as_object().unwrap().clone());
        let mut input = PortMap::new();
        input.insert(MAIN_PORT.to_owned(), vec![item.clone()]);

        for descriptor in reg.descriptors() {
            let node = reg.get(descriptor.node_type, descriptor.version).unwrap();
            let ctx = FakeContext::builder(NodeSpec::new("t", descriptor.node_type)).build();
            let outcome = node
                .execute(&ctx as &dyn NodeContext, input.clone())
                .await
                .unwrap();
            match outcome {
                NodeOutcome::Output(ports) => {
                    assert_eq!(ports.get(MAIN_PORT), Some(&vec![item.clone()]));
                }
                NodeOutcome::Suspend(_) => panic!("trigger should not suspend"),
            }
            assert_eq!(node.outputs(&json!({})), vec![MAIN_PORT]);
        }
    }

    #[tokio::test]
    async fn triggers_handle_empty_input() {
        let reg = registry();
        for descriptor in reg.descriptors() {
            let node = reg.get(descriptor.node_type, descriptor.version).unwrap();
            let ctx = FakeContext::builder(NodeSpec::new("t", descriptor.node_type)).build();
            let outcome = node
                .execute(&ctx as &dyn NodeContext, PortMap::new())
                .await
                .unwrap();
            assert_eq!(
                outcome,
                NodeOutcome::Output(PortMap::from([(MAIN_PORT.to_owned(), Vec::new())]))
            );
        }
    }

    #[test]
    fn webhook_and_schedule_validation() {
        let reg = registry();
        let webhook = reg.get("trigger.webhook", 1).unwrap();
        assert!(
            webhook
                .validate(&json!({ "path": "my-hook/v1" }))
                .is_empty()
        );
        assert!(!webhook.validate(&json!({ "path": "/leading" })).is_empty());
        assert!(!webhook.validate(&json!({ "path": "../escape" })).is_empty());
        assert!(!webhook.validate(&json!({ "path": "bad space" })).is_empty());

        let schedule = reg.get("trigger.schedule", 1).unwrap();
        assert!(
            schedule
                .validate(&json!({ "mode": "interval", "interval": 60_000 }))
                .is_empty()
        );
        assert!(
            !schedule
                .validate(&json!({ "mode": "interval", "interval": 0 }))
                .is_empty()
        );
        assert!(
            schedule
                .validate(&json!({ "mode": "cron", "cron": "0 9 * * 1-5" }))
                .is_empty()
        );
        assert!(
            !schedule
                .validate(&json!({ "mode": "cron", "cron": "0 9 *" }))
                .is_empty()
        );

        let form = reg.get("trigger.form", 1).unwrap();
        assert!(
            form.validate(&json!({
                "path": "contact",
                "title": "Contact",
                "fields": [{ "key": "email", "label": "Email", "type": "email", "required": true, "placeholder": "", "options": [] }],
                "ending": "redirect",
                "ending_url": "https://example.com/thanks"
            }))
            .is_empty()
        );
        assert!(
            !form
                .validate(&json!({
                    "path": "contact",
                    "ending": "redirect",
                    "ending_url": "javascript:alert(1)"
                }))
                .is_empty()
        );

        let telegram = reg.get("trigger.telegram", 1).unwrap();
        assert!(
            telegram
                .validate(&json!({ "allowed_chats": "12345, -10098765" }))
                .is_empty()
        );
        assert!(
            !telegram
                .validate(&json!({ "allowed_chats": "not-an-id" }))
                .is_empty()
        );
    }
}
