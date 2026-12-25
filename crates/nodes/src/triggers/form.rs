//! The `trigger.form` step.

use std::collections::HashSet;

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use super::{pass_through, trigger_descriptor, trigger_path_field, validate_trigger_path};

const FORM_FIELD_TYPES: &[&str] = &[
    "text",
    "long_text",
    "email",
    "number",
    "date",
    "select",
    "checkbox",
    "hidden",
];

struct FormTrigger {
    descriptor: NodeDescriptor,
}

impl FormTrigger {
    fn new() -> Self {
        let title = ParamField::new("title", "Form title", ParamKind::Text)
            .required()
            .default_value("")
            .help("Shown at the top of the public form.");

        let description =
            ParamField::new("description", "Description", ParamKind::LongText).default_value("");

        let fields = ParamField::new("fields", "Fields", ParamKind::FormFields)
            .required()
            .default_value(json!([]));

        let ending = ParamField::new(
            "ending",
            "After submission",
            ParamKind::Select(vec![
                SelectOption {
                    value: "message",
                    label: "Show a message",
                },
                SelectOption {
                    value: "redirect",
                    label: "Redirect to a URL",
                },
                SelectOption {
                    value: "last_step",
                    label: "Show last step output",
                },
            ]),
        )
        .required()
        .default_value("message");

        let ending_message = ParamField::new(
            "ending_message",
            "Confirmation message",
            ParamKind::LongText,
        )
        .required()
        .default_value("Thank you. Your response has been recorded.")
        .show_when("ending", vec![json!("message")]);

        let ending_url = ParamField::new("ending_url", "Redirect URL", ParamKind::Text)
            .required()
            .help("URL to send the visitor to after submitting.")
            .show_when("ending", vec![json!("redirect")]);

        let submit_label = ParamField::new("submit_label", "Submit button label", ParamKind::Text)
            .default_value("Submit");

        Self {
            descriptor: trigger_descriptor(
                "trigger.form",
                "Form",
                "Starts a workflow when someone submits a public form.",
                "file-text",
                vec![
                    trigger_path_field(),
                    title,
                    description,
                    fields,
                    ending,
                    ending_message,
                    ending_url,
                    submit_label,
                ],
            ),
        }
    }
}

#[async_trait]
impl Node for FormTrigger {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = validate_trigger_path(params);

        if let Some(fields) = params.get("fields").and_then(Value::as_array) {
            let mut seen = HashSet::new();
            for (i, field) in fields.iter().enumerate() {
                let path = format!("fields[{i}]");
                let Some(obj) = field.as_object() else {
                    issues.push(ParamIssue::new(path, "Each form field must be an object."));
                    continue;
                };
                match obj.get("key").and_then(Value::as_str).map(str::trim) {
                    Some(key) if !key.is_empty() => {
                        if !seen.insert(key.to_owned()) {
                            issues.push(ParamIssue::new(
                                format!("{path}.key"),
                                format!("The field key {key:?} is used twice."),
                            ));
                        }
                    }
                    _ => issues.push(ParamIssue::new(
                        format!("{path}.key"),
                        "Enter a key for this form field.",
                    )),
                }
                match obj.get("type").and_then(Value::as_str) {
                    Some(t) if FORM_FIELD_TYPES.contains(&t) => {}
                    Some(other) => issues.push(ParamIssue::new(
                        format!("{path}.type"),
                        format!(
                            "Unknown field type {other:?}. Choose one of: {}.",
                            FORM_FIELD_TYPES.join(", ")
                        ),
                    )),
                    None => issues.push(ParamIssue::new(
                        format!("{path}.type"),
                        "Choose a field type.",
                    )),
                }
            }
        }

        if params.get("ending").and_then(Value::as_str) == Some("redirect")
            && let Some(url) = params.get("ending_url").and_then(Value::as_str)
        {
            let trimmed = url.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with("https://")
                && !trimmed.starts_with("http://")
                && !trimmed.starts_with('/')
            {
                issues.push(ParamIssue::new(
                    "ending_url",
                    "Use a URL starting with https://, http://, or /.",
                ));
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
        Ok(pass_through(input))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(FormTrigger::new());
}
