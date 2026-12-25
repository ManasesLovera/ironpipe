//! The workflow file format.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Item, MAIN_PORT, WorkflowId};

/// The only supported value of [`Workflow::format`].
pub const FORMAT_VERSION: u32 = 1;

/// The extra output of a step whose `on_error` is `error_output`.
pub const ERROR_PORT: &str = "error";

/// A workflow definition. Parsing rejects unknown fields; [`crate::validate`] checks
/// the meaning.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    /// Format version.
    pub format: u32,
    /// The workflow's name.
    pub name: String,
    /// Workflow settings.
    #[serde(default)]
    pub settings: Settings,
    /// The steps.
    #[serde(default)]
    pub nodes: Vec<NodeSpec>,
    /// Connections between steps. Their order defines the order of joined input.
    #[serde(default)]
    pub edges: Vec<Edge>,
}

/// Why a workflow could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("{path}: {message}")]
pub struct ParseError {
    /// JSON path of the problem, such as `nodes[1].retry`; `.` is the whole document.
    pub path: String,
    /// What is wrong.
    pub message: String,
}

fn parse<'de, D>(deserializer: D) -> Result<Workflow, ParseError>
where
    D: serde::Deserializer<'de>,
{
    serde_path_to_error::deserialize(deserializer).map_err(|error| ParseError {
        path: error.path().to_string(),
        message: error.inner().to_string(),
    })
}

impl Workflow {
    /// An empty workflow with default settings.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            format: FORMAT_VERSION,
            name: name.into(),
            settings: Settings::default(),
            nodes: Vec::new(),
            edges: Vec::new(),
        }
    }

    /// Parses a workflow file.
    ///
    /// # Errors
    ///
    /// Returns the first syntax, type, or unknown-field problem with its JSON path.
    pub fn from_json(text: &str) -> Result<Self, ParseError> {
        let mut deserializer = serde_json::Deserializer::from_str(text);
        let workflow = parse(&mut deserializer)?;
        deserializer.end().map_err(|error| ParseError {
            path: ".".into(),
            message: error.to_string(),
        })?;
        Ok(workflow)
    }

    /// Parses a workflow from a JSON value.
    ///
    /// # Errors
    ///
    /// Same as [`Workflow::from_json`].
    pub fn from_value(value: Value) -> Result<Self, ParseError> {
        parse(value)
    }

    /// The step with this ID.
    #[must_use]
    pub fn node(&self, id: &str) -> Option<&NodeSpec> {
        self.nodes.iter().find(|node| node.id == id)
    }
}

/// Which runs are kept after they end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveRuns {
    /// Every run.
    #[default]
    All,
    /// Only failed runs.
    Failed,
    /// No finished runs.
    None,
}

/// Workflow-wide settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// IANA time zone name.
    pub timezone: String,
    /// Longest active time of a run.
    pub timeout_ms: u64,
    /// Workflow started when a published run fails.
    pub error_workflow: Option<WorkflowId>,
    /// Which finished runs are kept.
    pub save_runs: SaveRuns,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            timezone: "UTC".into(),
            timeout_ms: 300_000,
            error_workflow: None,
            save_runs: SaveRuns::All,
        }
    }
}

/// Where a step is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    /// Horizontal position.
    pub x: f64,
    /// Vertical position.
    pub y: f64,
}

/// What happens when a step fails after its last attempt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnError {
    /// Fail the run.
    #[default]
    Stop,
    /// Pass the input on with an `error` field.
    Continue,
    /// Send the error to the [`ERROR_PORT`] output.
    ErrorOutput,
}

/// How the delay between attempts grows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backoff {
    /// The same delay every time.
    #[default]
    Fixed,
    /// The delay doubles after each attempt.
    Exponential,
}

/// Retry settings for retryable errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Retry {
    /// Total attempts, including the first; 1 to 10.
    pub max_attempts: u32,
    /// Delay before the second attempt.
    pub delay_ms: u64,
    /// How the delay grows.
    pub backoff: Backoff,
}

impl Default for Retry {
    fn default() -> Self {
        Self {
            max_attempts: 1,
            delay_ms: 1000,
            backoff: Backoff::Fixed,
        }
    }
}

fn empty_object() -> Value {
    Value::Object(serde_json::Map::new())
}

fn default_timeout_ms() -> u64 {
    60_000
}

/// One step of a workflow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeSpec {
    /// Stable ID matching `[a-z][a-z0-9_]{0,63}`.
    pub id: String,
    /// Step type, such as `logic.if`.
    #[serde(rename = "type")]
    pub node_type: String,
    /// Version of the step type.
    pub type_version: u32,
    /// Display name.
    pub name: String,
    /// Canvas position.
    #[serde(default)]
    pub position: Position,
    /// Parameters, an object described by the step's descriptor.
    #[serde(default = "empty_object")]
    pub params: Value,
    /// A disabled step passes `main` input to `main` output.
    #[serde(default)]
    pub disabled: bool,
    /// The owner's notes.
    #[serde(default)]
    pub notes: String,
    /// Failure handling.
    #[serde(default)]
    pub on_error: OnError,
    /// Emit one empty item when the step produces nothing.
    #[serde(default)]
    pub always_output: bool,
    /// Retry settings.
    #[serde(default)]
    pub retry: Retry,
    /// Longest time of one attempt.
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// Items emitted on the first output instead of running the step, only in manual
    /// runs of a draft.
    #[serde(default)]
    pub mock_output: Option<Vec<Item>>,
}

impl NodeSpec {
    /// A version 1 step with default settings, named after its ID.
    pub fn new(id: impl Into<String>, node_type: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            name: id.clone(),
            id,
            node_type: node_type.into(),
            type_version: 1,
            position: Position::default(),
            params: empty_object(),
            disabled: false,
            notes: String::new(),
            on_error: OnError::Stop,
            always_output: false,
            retry: Retry::default(),
            timeout_ms: default_timeout_ms(),
            mock_output: None,
        }
    }

    /// Replaces the parameters.
    #[must_use]
    pub fn with_params(mut self, params: Value) -> Self {
        self.params = params;
        self
    }
}

fn main_port() -> String {
    MAIN_PORT.into()
}

/// A connection from an output of one step to an input of another.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    /// Source step ID.
    pub from: String,
    /// Source output name.
    #[serde(default = "main_port")]
    pub output: String,
    /// Target step ID.
    pub to: String,
    /// Target input name.
    #[serde(default = "main_port")]
    pub input: String,
}
