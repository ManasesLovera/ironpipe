//! The `trigger.form` step.

use std::sync::LazyLock;

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamField, ParamIssue, ParamKind, PortMap, async_trait,
};
use serde_json::{Value, json};

use super::{pass_through, select_kind, validate_path, validate_select};

const ENDINGS: &[&str] = &["message", "redirect", "last_step"];
const FIELD_TYPES: &[&str] = &[
    "text",
    "long_text",
    "email",
    "number",
    "date",
    "select",
    "checkbox",
];

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "trigger.form",
    version: 1,
    name: "Form trigger",
    description: "Starts a workflow when someone submits a public form.",
    group: NodeGroup::Trigger,
    icon: "file-input",
    inputs: Vec::new(),
    params: vec![
        ParamField::new("path", "Path", ParamKind::Text)
            .required()
            .once()
            .help(
                "Unique URL segment for /form/<path>. Generated randomly when a trigger is \
                 created; use letters, numbers, hyphens, or underscores.",
            ),
        ParamField::new("title", "Title", ParamKind::Text)
            .required()
            .default_value(""),
        ParamField::new("description", "Description", ParamKind::LongText).default_value(""),
        ParamField::new("fields", "Fields", ParamKind::FormFields)
            .required()
            .default_value(json!([])),
        ParamField::new(
            "ending",
            "After submitting",
            select_kind(&[
                ("message", "Show message"),
                ("redirect", "Redirect to URL"),
                ("last_step", "Last step output"),
            ]),
        )
        .default_value("message"),
        ParamField::new(
            "ending_message",
            "Confirmation message",
            ParamKind::LongText,
        )
        .default_value("Thank you. Your response has been recorded.")
        .show_when("ending", vec![json!("message")]),
        ParamField::new("ending_redirect_url", "Redirect URL", ParamKind::Text)
            .required()
            .show_when("ending", vec![json!("redirect")]),
    ],
    safe_to_repeat: true,
});

struct FormTrigger;

#[async_trait]
impl Node for FormTrigger {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = validate_path(params, "path");
        if let Some(issue) = validate_select(params, "ending", ENDINGS) {
            issues.push(issue);
        }
        if let Some(fields) = params.get("fields") {
            match fields.as_array() {
                Some(entries) => {
                    for (i, entry) in entries.iter().enumerate() {
                        let base = format!("fields[{i}]");
                        let Some(obj) = entry.as_object() else {
                            issues
                                .push(ParamIssue::new(base, "Each form field must be an object."));
                            continue;
                        };
                        if obj
                            .get("key")
                            .and_then(Value::as_str)
                            .is_none_or(|k| k.trim().is_empty())
                        {
                            issues.push(ParamIssue::new(
                                format!("{base}.key"),
                                "Enter a key for this form field.",
                            ));
                        }
                        if obj
                            .get("label")
                            .and_then(Value::as_str)
                            .is_none_or(|l| l.trim().is_empty())
                        {
                            issues.push(ParamIssue::new(
                                format!("{base}.label"),
                                "Enter a label for this form field.",
                            ));
                        }
                        match obj.get("type").and_then(Value::as_str) {
                            Some(t) if FIELD_TYPES.contains(&t) => {}
                            Some(t) => issues.push(ParamIssue::new(
                                format!("{base}.type"),
                                format!(
                                    "Unknown field type {t:?}. Choose one of: {}.",
                                    FIELD_TYPES.join(", ")
                                ),
                            )),
                            None => issues.push(ParamIssue::new(
                                format!("{base}.type"),
                                "Choose a field type.",
                            )),
                        }
                    }
                }
                None => issues.push(ParamIssue::new("fields", "Form fields must be an array.")),
            }
        }
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![MAIN_PORT.to_owned()]
    }

    async fn execute(
        &self,
        _ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        pass_through(input)
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(FormTrigger);
}
