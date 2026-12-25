//! Parsing, validation, and server rendering for public forms.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use serde_json::{Map, Number, Value};

use super::html::escape;
use super::layout::Branding;

/// Name of the spam honeypot field. Real visitors never fill it.
pub(crate) const HONEYPOT_FIELD: &str = "__ironpipe_hp";
/// Most fields a form may define.
const MAX_FIELDS: usize = 100;
/// Most options a select field may offer.
const MAX_OPTIONS: usize = 500;
/// Longest short text accepted from a visitor.
const MAX_TEXT_CHARS: usize = 10_000;
/// Longest long text accepted from a visitor.
const MAX_LONG_TEXT_CHARS: usize = 50_000;
/// Longest hidden field value accepted.
const MAX_HIDDEN_CHARS: usize = 2_000;

/// A form field type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldKind {
    /// Single-line text.
    Text,
    /// Multi-line text.
    LongText,
    /// A number.
    Number,
    /// An email address.
    Email,
    /// A calendar date in `YYYY-MM-DD` form.
    Date,
    /// One of the configured options.
    Select,
    /// A checked or unchecked box.
    Checkbox,
    /// A value the visitor does not see.
    Hidden,
}

impl FieldKind {
    /// Parses a stored field type. Unknown values are treated as text.
    fn parse(raw: Option<&str>) -> Self {
        match raw.unwrap_or("text") {
            "long_text" => Self::LongText,
            "number" => Self::Number,
            "email" => Self::Email,
            "date" => Self::Date,
            "select" => Self::Select,
            "checkbox" => Self::Checkbox,
            "hidden" => Self::Hidden,
            _ => Self::Text,
        }
    }
}

/// One configured form field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FormFieldDef {
    /// Key used in the submitted JSON item.
    pub(crate) key: String,
    /// Visible label.
    pub(crate) label: String,
    /// Control type.
    pub(crate) kind: FieldKind,
    /// Whether a value is required.
    pub(crate) required: bool,
    /// Placeholder hint.
    pub(crate) placeholder: String,
    /// Options of a select field.
    pub(crate) options: Vec<String>,
    /// Default value of a hidden field.
    pub(crate) default_value: Option<String>,
}

/// How the form ends after a valid submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FormEnding {
    /// Show a confirmation message.
    Message,
    /// Redirect to another URL.
    Redirect(String),
    /// Show the last step's output.
    LastStepOutput,
}

/// A parsed and sanitized form trigger configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FormConfig {
    /// Optional form title.
    pub(crate) title: String,
    /// Optional description.
    pub(crate) description: String,
    /// Fields in display order.
    pub(crate) fields: Vec<FormFieldDef>,
    /// Submit button label.
    pub(crate) submit_label: String,
    /// What happens after a valid submission.
    pub(crate) ending: FormEnding,
    /// Confirmation message for the message ending.
    pub(crate) ending_message: String,
}

impl FormConfig {
    /// Reads the trigger parameters, applying the descriptor defaults.
    #[must_use]
    pub(crate) fn parse(params: &Value) -> Self {
        let title = string_param(params, "title").trim().to_owned();
        let description = string_param(params, "description");
        let submit_label = {
            let label = string_param(params, "submit_label").trim().to_owned();
            if label.is_empty() {
                "Submit".to_owned()
            } else {
                label
            }
        };
        let ending_message = {
            let message = string_param(params, "ending_message");
            if message.trim().is_empty() {
                "Thank you. Your response has been recorded.".to_owned()
            } else {
                message
            }
        };
        let ending = match params.get("ending").and_then(Value::as_str) {
            Some("redirect") => safe_redirect_url(&string_param(params, "ending_url"))
                .map_or(FormEnding::Message, FormEnding::Redirect),
            Some("last_step") | Some("last_step_output") => FormEnding::LastStepOutput,
            _ => FormEnding::Message,
        };
        let fields = parse_fields(params.get("fields"));
        Self {
            title,
            description,
            fields,
            submit_label,
            ending,
            ending_message,
        }
    }

    /// The heading shown on the form and its result pages.
    #[must_use]
    pub(crate) fn heading(&self, branding: &Branding, workflow_name: &str) -> String {
        if !self.title.is_empty() {
            self.title.clone()
        } else if let Some(title) = &branding.title {
            title.clone()
        } else if !workflow_name.trim().is_empty() {
            workflow_name.trim().to_owned()
        } else {
            "Form".to_owned()
        }
    }
}

fn string_param(params: &Value, key: &str) -> String {
    params
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn parse_fields(raw: Option<&Value>) -> Vec<FormFieldDef> {
    let Some(entries) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut fields = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        if fields.len() >= MAX_FIELDS {
            break;
        }
        let Some(object) = entry.as_object() else {
            continue;
        };
        let key = object
            .get("key")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if key.is_empty() || key == HONEYPOT_FIELD || !seen.insert(key.to_owned()) {
            continue;
        }
        let kind = if object.get("hidden").and_then(Value::as_bool) == Some(true) {
            FieldKind::Hidden
        } else {
            FieldKind::parse(object.get("type").and_then(Value::as_str))
        };
        let label = object
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map_or_else(|| key.to_owned(), str::to_owned);
        let placeholder = object
            .get("placeholder")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let required = object
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let options = if kind == FieldKind::Select {
            object
                .get("options")
                .and_then(Value::as_array)
                .map(|options| {
                    options
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .filter(|option| !option.is_empty())
                        .take(MAX_OPTIONS)
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let default_value = if kind == FieldKind::Hidden {
            object
                .get("value")
                .and_then(Value::as_str)
                .or_else(|| object.get("placeholder").and_then(Value::as_str))
                .map(str::to_owned)
                .filter(|value| !value.is_empty())
        } else {
            None
        };
        fields.push(FormFieldDef {
            key: key.to_owned(),
            label,
            kind,
            required,
            placeholder,
            options,
            default_value,
        });
    }
    fields
}

/// Returns a safe redirect target, refusing schemes and protocol-relative URLs.
fn safe_redirect_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return url::Url::parse(trimmed).ok().map(|_| trimmed.to_owned());
    }
    if trimmed.starts_with('/') && !trimmed.starts_with("//") && !trimmed.starts_with("/\\") {
        return Some(trimmed.to_owned());
    }
    None
}

/// The result of validating one submission.
#[derive(Debug, Clone, Default)]
pub(crate) struct FormValidation {
    /// Values to re-render, preserving everything the visitor typed.
    pub(crate) values: HashMap<String, String>,
    /// Field errors by key.
    pub(crate) errors: BTreeMap<String, String>,
    /// The item to pass to the workflow when there are no errors.
    pub(crate) item: Option<Map<String, Value>>,
}

fn is_checked_value(value: Option<&String>) -> bool {
    match value {
        None => false,
        Some(raw) => matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "on" | "yes"
        ),
    }
}

/// Validates submitted form values against the trigger fields.
#[must_use]
pub(crate) fn validate(config: &FormConfig, submitted: &HashMap<String, String>) -> FormValidation {
    let mut result = FormValidation::default();
    let mut item = Map::new();
    for field in &config.fields {
        let raw = match field.kind {
            FieldKind::Checkbox => {
                if is_checked_value(submitted.get(&field.key)) {
                    "1".to_owned()
                } else {
                    String::new()
                }
            }
            FieldKind::Hidden => submitted
                .get(&field.key)
                .cloned()
                .or_else(|| field.default_value.clone())
                .unwrap_or_default(),
            _ => submitted.get(&field.key).cloned().unwrap_or_default(),
        };
        result.values.insert(field.key.clone(), raw.clone());
        let trimmed = raw.trim();
        let required = field.required;
        match field.kind {
            FieldKind::Text => {
                if required && trimmed.is_empty() {
                    result
                        .errors
                        .insert(field.key.clone(), "Enter a value.".to_owned());
                } else if raw.chars().count() > MAX_TEXT_CHARS {
                    result.errors.insert(
                        field.key.clone(),
                        format!("Use at most {MAX_TEXT_CHARS} characters."),
                    );
                } else {
                    item.insert(field.key.clone(), Value::String(raw));
                }
            }
            FieldKind::LongText => {
                if required && trimmed.is_empty() {
                    result
                        .errors
                        .insert(field.key.clone(), "Enter a value.".to_owned());
                } else if raw.chars().count() > MAX_LONG_TEXT_CHARS {
                    result.errors.insert(
                        field.key.clone(),
                        format!("Use at most {MAX_LONG_TEXT_CHARS} characters."),
                    );
                } else {
                    item.insert(field.key.clone(), Value::String(raw));
                }
            }
            FieldKind::Email => {
                if trimmed.is_empty() {
                    if required {
                        result
                            .errors
                            .insert(field.key.clone(), "Enter an email address.".to_owned());
                    } else {
                        item.insert(field.key.clone(), Value::String(raw));
                    }
                } else if raw.chars().count() > 254 || !valid_email(trimmed) {
                    result.errors.insert(
                        field.key.clone(),
                        "Enter an email address like name@example.com.".to_owned(),
                    );
                } else {
                    item.insert(field.key.clone(), Value::String(raw));
                }
            }
            FieldKind::Number => {
                if trimmed.is_empty() {
                    if required {
                        result
                            .errors
                            .insert(field.key.clone(), "Enter a number.".to_owned());
                    } else {
                        item.insert(field.key.clone(), Value::Null);
                    }
                } else {
                    match parse_number(trimmed) {
                        Some(number) => {
                            item.insert(field.key.clone(), Value::Number(number));
                        }
                        None => {
                            result
                                .errors
                                .insert(field.key.clone(), "Enter a number.".to_owned());
                        }
                    }
                }
            }
            FieldKind::Date => {
                if trimmed.is_empty() {
                    if required {
                        result
                            .errors
                            .insert(field.key.clone(), "Choose a date.".to_owned());
                    } else {
                        item.insert(field.key.clone(), Value::String(raw));
                    }
                } else if valid_date(trimmed) {
                    item.insert(field.key.clone(), Value::String(trimmed.to_owned()));
                } else {
                    result.errors.insert(
                        field.key.clone(),
                        "Enter a date as year-month-day.".to_owned(),
                    );
                }
            }
            FieldKind::Select => {
                if trimmed.is_empty() && required {
                    result
                        .errors
                        .insert(field.key.clone(), "Choose an option.".to_owned());
                } else if !trimmed.is_empty() && !field.options.iter().any(|option| option == &raw)
                {
                    result.errors.insert(
                        field.key.clone(),
                        "Choose one of the listed options.".to_owned(),
                    );
                } else {
                    item.insert(field.key.clone(), Value::String(raw));
                }
            }
            FieldKind::Checkbox => {
                let checked = raw == "1";
                if required && !checked {
                    result
                        .errors
                        .insert(field.key.clone(), "Check this box to continue.".to_owned());
                } else {
                    item.insert(field.key.clone(), Value::Bool(checked));
                }
            }
            FieldKind::Hidden => {
                if required && trimmed.is_empty() {
                    result.errors.insert(
                        field.key.clone(),
                        "A required value is missing. Reload the page and try again.".to_owned(),
                    );
                } else if raw.chars().count() > MAX_HIDDEN_CHARS {
                    result.errors.insert(
                        field.key.clone(),
                        format!("Use at most {MAX_HIDDEN_CHARS} characters."),
                    );
                } else {
                    item.insert(field.key.clone(), Value::String(raw));
                }
            }
        }
    }
    if result.errors.is_empty() {
        result.item = Some(item);
    }
    result
}

fn parse_number(text: &str) -> Option<Number> {
    if let Ok(value) = text.parse::<i64>() {
        return Some(Number::from(value));
    }
    if let Ok(value) = text.parse::<u64>() {
        return Some(Number::from(value));
    }
    let value = text.parse::<f64>().ok()?;
    if !value.is_finite() {
        return None;
    }
    Number::from_f64(value)
}

fn valid_date(text: &str) -> bool {
    text.len() == 10 && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
}

fn valid_email(text: &str) -> bool {
    if text.chars().any(char::is_whitespace) || text.chars().count() > 254 {
        return false;
    }
    let Some((local, domain)) = text.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return false;
    }
    if !domain.contains('.') || domain.starts_with('.') || domain.ends_with('.') {
        return false;
    }
    domain
        .split('.')
        .all(|label| !label.is_empty() && !label.starts_with('-') && !label.ends_with('-'))
}

/// Renders the form body inside the shared layout.
#[must_use]
pub(crate) fn render_form(
    config: &FormConfig,
    heading: &str,
    action: &str,
    values: &HashMap<String, String>,
    errors: &BTreeMap<String, String>,
    form_error: Option<&str>,
) -> String {
    let mut html = String::new();
    html.push_str("<section class=\"card\">\n<h1>");
    html.push_str(&escape(heading));
    html.push_str("</h1>\n");
    if !config.description.trim().is_empty() {
        html.push_str("<p class=\"description\">");
        html.push_str(&escape(&config.description));
        html.push_str("</p>\n");
    }
    if let Some(message) = form_error {
        let _ = writeln!(
            html,
            "<div class=\"alert\" role=\"alert\"><p>{}</p></div>",
            escape(message)
        );
    }
    if !errors.is_empty() {
        html.push_str("<div class=\"alert\" role=\"alert\"><p>Fix the highlighted fields and try again.</p><ul>");
        for (index, field) in config.fields.iter().enumerate() {
            if let Some(error) = errors.get(&field.key) {
                let _ = write!(
                    html,
                    "<li><a href=\"#field-{index}\">{}: {}</a></li>",
                    escape(&field.label),
                    escape(error)
                );
            }
        }
        html.push_str("</ul></div>\n");
    }
    let _ = writeln!(html, "<form method=\"post\" action=\"{}\">", escape(action));
    for (index, field) in config.fields.iter().enumerate() {
        let id = format!("field-{index}");
        let value = values
            .get(&field.key)
            .cloned()
            .or_else(|| {
                if field.kind == FieldKind::Hidden {
                    field.default_value.clone()
                } else {
                    None
                }
            })
            .unwrap_or_default();
        let error = errors.get(&field.key);
        let error_id = format!("{id}-error");
        let described = if error.is_some() {
            format!(" aria-describedby=\"{error_id}\" aria-invalid=\"true\"")
        } else {
            String::new()
        };
        if field.kind == FieldKind::Hidden {
            let _ = writeln!(
                html,
                "<input type=\"hidden\" id=\"{id}\" name=\"{}\" value=\"{}\"{described}>",
                escape(&field.key),
                escape(&value)
            );
            continue;
        }
        html.push_str("<div class=\"field\">\n");
        match field.kind {
            FieldKind::Checkbox => {
                let checked = value == "1";
                let _ = writeln!(
                    html,
                    "<label class=\"check-label\" for=\"{id}\"><input type=\"checkbox\" id=\"{id}\" name=\"{}\" value=\"1\"{} {}> <span>{}</span></label>",
                    escape(&field.key),
                    if checked { " checked" } else { "" },
                    if field.required { "required" } else { "" },
                    escape(&field.label)
                );
            }
            FieldKind::Select => {
                let _ = writeln!(
                    html,
                    "<label for=\"{id}\">{}</label>\n<select id=\"{id}\" name=\"{}\"{}{described}>",
                    escape(&field.label),
                    escape(&field.key),
                    if field.required { " required" } else { "" }
                );
                let has_value = field.options.iter().any(|option| option == &value);
                let placeholder_selected = if value.is_empty() || !has_value {
                    " selected"
                } else {
                    ""
                };
                let empty_label = if field.placeholder.is_empty() {
                    "Choose an option"
                } else {
                    field.placeholder.as_str()
                };
                let _ = writeln!(
                    html,
                    "<option value=\"\"{placeholder_selected}>{}</option>",
                    escape(empty_label)
                );
                for option in &field.options {
                    let selected = if option == &value { " selected" } else { "" };
                    let _ = writeln!(
                        html,
                        "<option value=\"{}\"{selected}>{}</option>",
                        escape(option),
                        escape(option)
                    );
                }
                html.push_str("</select>\n");
            }
            FieldKind::LongText => {
                let _ = write!(
                    html,
                    "<label for=\"{id}\">{}</label>\n<textarea id=\"{id}\" name=\"{}\"{}{}{described}",
                    escape(&field.label),
                    escape(&field.key),
                    if field.required { " required" } else { "" },
                    placeholder_attr(&field.placeholder)
                );
                let _ = writeln!(html, ">{}</textarea>", escape(&value));
            }
            FieldKind::Text | FieldKind::Email | FieldKind::Number | FieldKind::Date => {
                let (input_type, extra) = match field.kind {
                    FieldKind::Email => ("email", " autocomplete=\"email\""),
                    FieldKind::Number => ("number", " step=\"any\" inputmode=\"decimal\""),
                    FieldKind::Date => ("date", ""),
                    _ => ("text", ""),
                };
                let _ = writeln!(
                    html,
                    "<label for=\"{id}\">{}</label>\n<input type=\"{input_type}\" id=\"{id}\" name=\"{}\" value=\"{}\"{}{}{described}{extra}>",
                    escape(&field.label),
                    escape(&field.key),
                    escape(&value),
                    placeholder_attr(&field.placeholder),
                    if field.required { " required" } else { "" }
                );
            }
            FieldKind::Hidden => {}
        }
        if let Some(error) = error {
            let _ = writeln!(
                html,
                "<p class=\"field-error\" id=\"{error_id}\">{}</p>",
                escape(error)
            );
        }
        html.push_str("</div>\n");
    }
    let _ = writeln!(
        html,
        "<div class=\"hp\" aria-hidden=\"true\"><label for=\"hp-honeypot\">Leave this empty</label><input type=\"text\" id=\"hp-honeypot\" name=\"{HONEYPOT_FIELD}\" tabindex=\"-1\" autocomplete=\"off\"></div>"
    );
    let _ = write!(
        html,
        "<div class=\"actions\"><button type=\"submit\">{}</button></div>\n</form>\n</section>",
        escape(&config.submit_label)
    );
    html
}

fn placeholder_attr(placeholder: &str) -> String {
    if placeholder.is_empty() {
        String::new()
    } else {
        format!(" placeholder=\"{}\"", escape(placeholder))
    }
}

/// Renders a confirmation message page body.
#[must_use]
pub(crate) fn render_confirmation(heading: &str, message: &str) -> String {
    format!(
        "<section class=\"card\"><h1>{}</h1><p class=\"confirmation\" role=\"status\">{}</p></section>",
        escape(heading),
        escape(message)
    )
}

/// Renders the last step's output page body.
#[must_use]
pub(crate) fn render_output(heading: &str, output: &str) -> String {
    format!(
        "<section class=\"card\"><h1>{}</h1><pre class=\"output\" tabindex=\"0\">{}</pre></section>",
        escape(heading),
        escape(output)
    )
}
