//! The `trigger.form` step.

use ironpipe_core::{
    Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use super::{check_choice, check_path, check_string, passthrough, path_field, trigger_descriptor};

const FIELD_TYPES: &[&str] = &[
    "text",
    "long_text",
    "email",
    "number",
    "date",
    "select",
    "checkbox",
];
const ENDINGS: &[&str] = &["message", "redirect", "last_step"];
const FORBIDDEN_KEYS: &[&str] = &["__proto__", "constructor", "prototype"];

struct FormNode {
    descriptor: NodeDescriptor,
}

impl FormNode {
    fn new() -> Self {
        Self {
            descriptor: trigger_descriptor(
                "trigger.form",
                "Form",
                "Start a run when a visitor submits a public form.",
                "clipboard-list",
                vec![
                    path_field(
                        "Part of the URL after /form/. It is already filled with a random \
                         value; keep it hard to guess, or replace it with a readable path.",
                    ),
                    ParamField::new("title", "Title", ParamKind::Text)
                        .required()
                        .default_value("Form")
                        .help("Title shown at the top of the form page."),
                    ParamField::new("description", "Description", ParamKind::LongText)
                        .help("Short text shown under the title."),
                    ParamField::new("fields", "Fields", ParamKind::FormFields)
                        .required()
                        .help(
                            "Fields shown on the form. Each field has a key used in the run \
                             data, a label, and a type.",
                        ),
                    ParamField::new(
                        "ending",
                        "After submitting",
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
                                label: "Show the last step's output",
                            },
                        ]),
                    )
                    .default_value("message")
                    .help("What the visitor sees after submitting the form."),
                    ParamField::new("ending_message", "Message", ParamKind::LongText)
                        .required()
                        .default_value("Thanks! Your response was received.")
                        .help("Text shown after submitting.")
                        .show_when("ending", vec![json!("message")]),
                    ParamField::new("redirect_url", "Redirect URL", ParamKind::Text)
                        .required()
                        .help("Full URL to send visitors to, starting with http:// or https://.")
                        .show_when("ending", vec![json!("redirect")]),
                ],
            ),
        }
    }
}

fn validate_form_fields(fields: &Value, issues: &mut Vec<ParamIssue>) {
    let Some(list) = fields.as_array() else {
        issues.push(ParamIssue::new(
            "fields",
            "Fields must be a list of form fields.",
        ));
        return;
    };
    let mut seen: Vec<String> = Vec::new();
    for (i, field) in list.iter().enumerate() {
        let prefix = format!("fields[{i}]");
        let Some(entry) = field.as_object() else {
            issues.push(ParamIssue::new(
                prefix,
                "Each form field must be an object with key, label, and type.",
            ));
            continue;
        };
        match entry.get("key") {
            None | Some(Value::Null) => {
                issues.push(ParamIssue::new(
                    format!("{prefix}.key"),
                    "Enter a key for this field, such as email.",
                ));
            }
            Some(Value::String(raw)) => {
                let key = raw.trim();
                if key.is_empty() {
                    issues.push(ParamIssue::new(
                        format!("{prefix}.key"),
                        "Enter a key for this field, such as email.",
                    ));
                } else if raw != key {
                    issues.push(ParamIssue::new(
                        format!("{prefix}.key"),
                        "Remove the spaces at the start or end of the key.",
                    ));
                } else if key.len() > 64
                    || !key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                {
                    issues.push(ParamIssue::new(
                        format!("{prefix}.key"),
                        "Use letters, digits, underscores, and hyphens only, up to 64 \
                         characters.",
                    ));
                } else if FORBIDDEN_KEYS.contains(&key) {
                    issues.push(ParamIssue::new(
                        format!("{prefix}.key"),
                        format!(
                            "The key \"{key}\" is not allowed. Choose another key, such as \
                             email."
                        ),
                    ));
                } else if seen.iter().any(|known| known == key) {
                    issues.push(ParamIssue::new(
                        format!("{prefix}.key"),
                        format!("The key {key:?} appears twice. Give each field a different key."),
                    ));
                } else {
                    seen.push(key.to_owned());
                }
            }
            Some(_) => issues.push(ParamIssue::new(
                format!("{prefix}.key"),
                "The field key must be text, such as email.",
            )),
        }
        match entry.get("label") {
            None | Some(Value::Null) => issues.push(ParamIssue::new(
                format!("{prefix}.label"),
                "Enter a label for this field.",
            )),
            Some(Value::String(label)) if !label.trim().is_empty() => {}
            Some(Value::String(_)) => issues.push(ParamIssue::new(
                format!("{prefix}.label"),
                "Enter a label for this field.",
            )),
            Some(_) => issues.push(ParamIssue::new(
                format!("{prefix}.label"),
                "The label must be text.",
            )),
        }
        let field_type = match entry.get("type") {
            Some(Value::String(kind)) if FIELD_TYPES.contains(&kind.as_str()) => {
                Some(kind.as_str())
            }
            Some(Value::String(kind)) => {
                issues.push(ParamIssue::new(
                    format!("{prefix}.type"),
                    format!(
                        "Unknown field type {kind:?}. Choose one of: {}.",
                        FIELD_TYPES.join(", ")
                    ),
                ));
                None
            }
            None | Some(Value::Null) => {
                issues.push(ParamIssue::new(
                    format!("{prefix}.type"),
                    "Choose a field type.",
                ));
                None
            }
            Some(_) => {
                issues.push(ParamIssue::new(
                    format!("{prefix}.type"),
                    "The field type must be text.",
                ));
                None
            }
        };
        match entry.get("required") {
            None | Some(Value::Null) | Some(Value::Bool(_)) => {}
            Some(_) => issues.push(ParamIssue::new(
                format!("{prefix}.required"),
                "Required must be true or false.",
            )),
        }
        match entry.get("placeholder") {
            None | Some(Value::Null) | Some(Value::String(_)) => {}
            Some(_) => issues.push(ParamIssue::new(
                format!("{prefix}.placeholder"),
                "The placeholder must be text.",
            )),
        }
        match entry.get("options") {
            None | Some(Value::Null) => {
                if field_type == Some("select") {
                    issues.push(ParamIssue::new(
                        format!("{prefix}.options"),
                        "Add at least one option for a select field.",
                    ));
                }
            }
            Some(Value::Array(options)) => {
                for (j, option) in options.iter().enumerate() {
                    match option {
                        Value::String(text) if !text.trim().is_empty() => {}
                        _ => issues.push(ParamIssue::new(
                            format!("{prefix}.options[{j}]"),
                            "Enter a non-empty text option.",
                        )),
                    }
                }
                if field_type == Some("select") && options.is_empty() {
                    issues.push(ParamIssue::new(
                        format!("{prefix}.options"),
                        "Add at least one option for a select field.",
                    ));
                }
            }
            Some(_) => issues.push(ParamIssue::new(
                format!("{prefix}.options"),
                "Options must be a list of text values.",
            )),
        }
    }
}

#[async_trait]
impl Node for FormNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        check_path(params, &mut issues);
        check_choice(params, "ending", ENDINGS, &mut issues);
        check_string(
            params,
            "title",
            "The title must be text, such as Contact us.",
            &mut issues,
        );
        check_string(
            params,
            "description",
            "The description must be text.",
            &mut issues,
        );
        check_string(
            params,
            "ending_message",
            "The message must be text.",
            &mut issues,
        );
        check_string(
            params,
            "redirect_url",
            "The redirect URL must be text, starting with http:// or https://.",
            &mut issues,
        );
        match params.get("fields") {
            None | Some(Value::Null) => {}
            Some(Value::String(text)) if text.trim().is_empty() => {
                // The core validator reports blank required fields.
            }
            Some(fields) => validate_form_fields(fields, &mut issues),
        }
        let ending = params
            .get("ending")
            .and_then(Value::as_str)
            .unwrap_or("message");
        if ending == "redirect"
            && let Some(Value::String(raw)) = params.get("redirect_url")
            && !raw.trim().is_empty()
        {
            let valid = url::Url::parse(raw).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
            });
            if !valid {
                issues.push(ParamIssue::new(
                    "redirect_url",
                    "Enter a full URL starting with http:// or https://.",
                ));
            }
        }
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec!["main".into()]
    }

    async fn execute(
        &self,
        _ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        passthrough(input)
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(FormNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::{Value, json};

    use super::*;

    fn node() -> FormNode {
        FormNode::new()
    }

    fn form_params() -> Value {
        json!({
            "path": "contact",
            "title": "Contact us",
            "fields": [
                {"key": "email", "label": "Email", "type": "email", "required": true,
                 "placeholder": "you@example.com", "options": []},
                {"key": "topic", "label": "Topic", "type": "select", "required": false,
                 "placeholder": "", "options": ["Support", "Sales"]}
            ],
            "ending": "message",
            "ending_message": "Thanks!"
        })
    }

    #[tokio::test]
    async fn passes_submitted_items_through() {
        let node = node();
        let item = Item::new(match json!({"email": "a@b.c", "topic": "Sales"}) {
            Value::Object(map) => map,
            _ => panic!("object"),
        });
        let ctx =
            FakeContext::builder(NodeSpec::new("form", "trigger.form").with_params(form_params()))
                .descriptor(node.descriptor())
                .items(vec![item.clone()])
                .build();
        let mut input = PortMap::new();
        input.insert("main".into(), vec![item.clone()]);
        let NodeOutcome::Output(out) = node.execute(&ctx, input).await.expect("run") else {
            panic!("trigger does not suspend");
        };
        assert_eq!(out["main"], [item]);
        let NodeOutcome::Output(out) = node
            .execute(
                &FakeContext::builder(NodeSpec::new("form", "trigger.form"))
                    .descriptor(node.descriptor())
                    .build(),
                PortMap::new(),
            )
            .await
            .expect("run")
        else {
            panic!("trigger does not suspend");
        };
        assert!(out["main"].is_empty());
    }

    #[test]
    fn validates_form_fields_and_ending() {
        let node = node();
        assert!(node.validate(&form_params()).is_empty());
        let issues = node.validate(&json!({
            "path": "contact",
            "title": "Contact",
            "fields": [
                {"key": "__proto__", "label": "Bad", "type": "text"},
                {"key": "email", "label": "Email", "type": "email"},
                {"key": "email", "label": "", "type": "url"},
                {"key": "topic", "label": "Topic", "type": "select", "options": []},
                {"key": "bad key", "label": "Bad key", "type": "text"},
                "nope"
            ],
            "ending": "redirect",
            "redirect_url": "ftp://example.com"
        }));
        assert!(
            issues
                .iter()
                .any(|i| i.path == "fields[0].key" && i.message.contains("not allowed"))
        );
        assert!(
            issues
                .iter()
                .any(|i| i.path == "fields[2].key" && i.message.contains("twice"))
        );
        assert!(issues.iter().any(|i| i.path == "fields[2].label"));
        assert!(issues.iter().any(|i| i.path == "fields[2].type"));
        assert!(issues.iter().any(|i| i.path == "fields[3].options"));
        assert!(issues.iter().any(|i| i.path == "fields[4].key"));
        assert!(issues.iter().any(|i| i.path == "fields[5]"));
        assert!(issues.iter().any(|i| i.path == "redirect_url"));
        let issues = node.validate(&json!({"fields": "nope"}));
        assert!(issues.iter().any(|i| i.path == "fields"));
        let issues = node.validate(&json!({
            "fields": [{"key": "email", "label": "Email", "type": "email"}],
            "ending": "redirect",
            "redirect_url": "https://example.com/thanks"
        }));
        assert!(issues.is_empty());
        assert_eq!(node.outputs(&json!({})), ["main"]);
        let mut registry = NodeRegistry::new();
        register(&mut registry);
    }
}
