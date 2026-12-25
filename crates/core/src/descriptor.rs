//! Step descriptors. They drive validation and the editor's settings form.

use serde::Serialize;
use serde_json::Value;

/// The palette group of a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeGroup {
    /// Starts runs. Triggers have no inputs.
    Trigger,
    /// Controls the flow and shapes data.
    Logic,
    /// Does something.
    Action,
    /// Calls a model.
    Ai,
}

/// Describes a step type.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NodeDescriptor {
    /// Type name, such as `logic.if`.
    #[serde(rename = "type")]
    pub node_type: &'static str,
    /// Type version.
    pub version: u32,
    /// Display name.
    pub name: &'static str,
    /// One-sentence description.
    pub description: &'static str,
    /// Palette group.
    pub group: NodeGroup,
    /// Lucide icon name.
    pub icon: &'static str,
    /// Input port names; empty for triggers.
    pub inputs: Vec<&'static str>,
    /// Settings form fields.
    pub params: Vec<ParamField>,
    /// Whether the step may run again after a crash interrupted it.
    pub safe_to_repeat: bool,
}

/// One choice of a [`ParamKind::Select`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SelectOption {
    /// Stored value.
    pub value: &'static str,
    /// Display text.
    pub label: &'static str,
}

/// The kind of form control, serialized as `{ "type": ..., "value": ... }`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ParamKind {
    /// One line of text.
    Text,
    /// Several lines of text.
    LongText,
    /// A number.
    Number,
    /// A switch.
    Boolean,
    /// One of the options.
    Select(Vec<SelectOption>),
    /// Any JSON.
    Json,
    /// Source code.
    Code,
    /// Name and value pairs.
    KeyValue,
    /// A list of objects with these fields.
    List(Vec<ParamField>),
    /// A condition list.
    Conditions,
    /// A credential ID of this credential type.
    Credential(&'static str),
    /// A workflow ID.
    Workflow,
    /// A cron expression.
    Cron,
    /// A length of time.
    Duration,
    /// Form field definitions.
    FormFields,
}

/// Shows a field only when another field of the same object has one of these values.
/// A hidden field is never required.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShowWhen {
    /// The other field's key.
    pub key: &'static str,
    /// Values that show this field.
    pub equals: Vec<Value>,
}

/// One field of a step's settings form.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParamField {
    /// Key in the parameters object.
    pub key: &'static str,
    /// Display label.
    pub label: &'static str,
    /// Help text.
    pub help: Option<&'static str>,
    /// Form control.
    pub kind: ParamKind,
    /// Whether a value must be given, unless there is a default.
    pub required: bool,
    /// Value used when the key is absent; `null` for none.
    pub default: Value,
    /// Whether `{{ }}` is resolved in this field.
    pub expressions: bool,
    /// Resolve once, with the first item, instead of for each item.
    pub once: bool,
    /// When the field is shown.
    pub show_when: Option<ShowWhen>,
}

impl ParamField {
    /// An optional field without default or expressions.
    #[must_use]
    pub fn new(key: &'static str, label: &'static str, kind: ParamKind) -> Self {
        Self {
            key,
            label,
            help: None,
            kind,
            required: false,
            default: Value::Null,
            expressions: false,
            once: false,
            show_when: None,
        }
    }

    /// Makes the field required.
    #[must_use]
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// Sets the help text.
    #[must_use]
    pub fn help(mut self, help: &'static str) -> Self {
        self.help = Some(help);
        self
    }

    /// Sets the default value.
    #[must_use]
    pub fn default_value(mut self, value: impl Into<Value>) -> Self {
        self.default = value.into();
        self
    }

    /// Allows expressions.
    #[must_use]
    pub fn expressions(mut self) -> Self {
        self.expressions = true;
        self
    }

    /// Resolves the field once per step instead of per item.
    #[must_use]
    pub fn once(mut self) -> Self {
        self.once = true;
        self
    }

    /// Shows the field only when `key` has one of `equals`.
    #[must_use]
    pub fn show_when(mut self, key: &'static str, equals: Vec<Value>) -> Self {
        self.show_when = Some(ShowWhen { key, equals });
        self
    }
}

/// A problem a step found in its parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParamIssue {
    /// Path inside the parameters, such as `rules[0].name`; empty for all of them.
    pub path: String,
    /// What is wrong and how to fix it.
    pub message: String,
}

impl ParamIssue {
    /// Creates an issue.
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}
