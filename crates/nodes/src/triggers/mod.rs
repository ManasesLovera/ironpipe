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
    MAIN_PORT, NodeError, NodeOutcome, NodeRegistry, ParamIssue, ParamKind, PortMap, SelectOption,
};
use rand::Rng;
use serde_json::Value;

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

/// Generates a random, URL-safe trigger path with 144 bits of entropy.
///
/// The server calls this when creating a webhook, form, or chat trigger.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Export from lib.rs via: pub use triggers::random_trigger_path;"
    )
)]
#[must_use]
pub fn random_trigger_path() -> String {
    let mut bytes = [0u8; 18];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn pass_through(mut input: PortMap) -> Result<NodeOutcome, NodeError> {
    let items = input.remove(MAIN_PORT).unwrap_or_default();
    Ok(NodeOutcome::Output(PortMap::from([(
        MAIN_PORT.to_owned(),
        items,
    )])))
}

pub(crate) fn select_kind(options: &[(&'static str, &'static str)]) -> ParamKind {
    ParamKind::Select(
        options
            .iter()
            .map(|&(value, label)| SelectOption { value, label })
            .collect(),
    )
}

pub(crate) fn validate_path(params: &Value, key: &str) -> Vec<ParamIssue> {
    let Some(path) = params.get(key).and_then(Value::as_str) else {
        return Vec::new();
    };
    if path.is_empty() {
        return Vec::new();
    }
    if path.len() > 128 {
        return vec![ParamIssue::new(
            key,
            "Path must be 128 characters or fewer.",
        )];
    }
    if !path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return vec![ParamIssue::new(
            key,
            "Use only letters, numbers, hyphens, or underscores in the path.",
        )];
    }
    Vec::new()
}

pub(crate) fn validate_select(params: &Value, key: &str, allowed: &[&str]) -> Option<ParamIssue> {
    let value = params.get(key)?;
    match value.as_str() {
        Some(v) if allowed.contains(&v) => None,
        Some(v) => Some(ParamIssue::new(
            key,
            format!(
                "Invalid value {v:?}. Choose one of: {}.",
                allowed.join(", ")
            ),
        )),
        None => Some(ParamIssue::new(key, "Value must be a string.")),
    }
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::json;

    use super::*;

    fn registry() -> NodeRegistry {
        let mut reg = NodeRegistry::new();
        register(&mut reg);
        crate::logic::filter::register(&mut reg);
        crate::logic::if_::register(&mut reg);
        crate::logic::merge::register(&mut reg);
        crate::logic::set::register(&mut reg);
        crate::logic::stop::register(&mut reg);
        crate::logic::switch::register(&mut reg);
        reg
    }

    #[test]
    fn random_trigger_path_is_url_safe_and_at_least_128_bits() {
        let a = random_trigger_path();
        let b = random_trigger_path();
        assert_ne!(a, b);
        assert_eq!(a.len(), 24);
        assert!(
            a.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        );
        let decoded = URL_SAFE_NO_PAD.decode(&a).unwrap();
        assert!(decoded.len() >= 16);
    }

    #[tokio::test]
    async fn all_triggers_pass_start_items_through() {
        let reg = registry();
        for node_type in [
            "trigger.manual",
            "trigger.webhook",
            "trigger.schedule",
            "trigger.form",
            "trigger.chat",
            "trigger.telegram",
            "trigger.workflow_call",
            "trigger.error",
        ] {
            let node = reg.get(node_type, 1).unwrap();
            assert!(node.descriptor().inputs.is_empty(), "{node_type}");
            assert!(node.descriptor().safe_to_repeat, "{node_type}");
            assert_eq!(node.outputs(&json!({})), vec![MAIN_PORT]);

            let item = Item::new(json!({ "hello": node_type }).as_object().unwrap().clone());
            let spec = NodeSpec::new("t", node_type);
            let ctx = FakeContext::builder(spec).items(vec![item.clone()]).build();
            let input = PortMap::from([(MAIN_PORT.to_owned(), vec![item.clone()])]);
            let out = match node.execute(&ctx, input).await.unwrap() {
                NodeOutcome::Output(map) => map,
                NodeOutcome::Suspend(_) => panic!("{node_type} suspended"),
            };
            assert_eq!(out[MAIN_PORT], vec![item], "{node_type}");

            let empty_ctx = FakeContext::builder(NodeSpec::new("t", node_type)).build();
            let empty_out = match node.execute(&empty_ctx, PortMap::new()).await.unwrap() {
                NodeOutcome::Output(map) => map,
                NodeOutcome::Suspend(_) => panic!("{node_type} suspended"),
            };
            assert!(empty_out[MAIN_PORT].is_empty(), "{node_type}");
        }
    }

    #[test]
    fn trigger_validation_checks_paths_modes_and_fields() {
        let reg = registry();

        let webhook = reg.get("trigger.webhook", 1).unwrap();
        assert!(
            webhook
                .validate(&json!({ "path": "my-hook_1", "method": "POST", "auth": "hmac", "response_mode": "respond_step" }))
                .is_empty()
        );
        assert!(
            !webhook
                .validate(&json!({ "path": "../evil", "method": "TRACE", "response_mode": "bad" }))
                .is_empty()
        );

        let schedule = reg.get("trigger.schedule", 1).unwrap();
        assert!(
            schedule
                .validate(
                    &json!({ "mode": "cron", "cron": "0 9 * * 1-5", "missed_run": "run_latest" })
                )
                .is_empty()
        );
        assert!(
            !schedule
                .validate(&json!({ "mode": "cron", "cron": "* * *" }))
                .is_empty()
        );
        assert!(
            !schedule
                .validate(&json!({ "mode": "interval", "interval": 0 }))
                .is_empty()
        );

        let form = reg.get("trigger.form", 1).unwrap();
        assert!(
            form.validate(&json!({
                "path": "contact",
                "ending": "message",
                "fields": [{ "key": "email", "label": "Email", "type": "email", "required": true, "placeholder": "", "options": [] }]
            }))
            .is_empty()
        );
        assert!(
            !form
                .validate(&json!({ "fields": [{ "key": "", "label": "", "type": "bogus" }] }))
                .is_empty()
        );

        let chat = reg.get("trigger.chat", 1).unwrap();
        assert!(
            chat.validate(&json!({ "path": "support", "access": "password" }))
                .is_empty()
        );
        assert!(!chat.validate(&json!({ "access": "unknown" })).is_empty());

        let telegram = reg.get("trigger.telegram", 1).unwrap();
        assert!(
            telegram
                .validate(&json!({ "allowed_chats": "123, -456" }))
                .is_empty()
        );
        assert!(
            !telegram
                .validate(&json!({ "allowed_chats": "abc" }))
                .is_empty()
        );
    }

    #[test]
    fn descriptor_snapshots() {
        let reg = registry();
        let descriptors: Vec<_> = reg.descriptors().collect();
        insta::assert_json_snapshot!("descriptors", descriptors);
    }
}
