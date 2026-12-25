//! What expressions and scripts see, and the engine that runs them.

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::{
    Item, JsonMap, LogEntry, NodeDescriptor, ParamField, ParamKind, RunId, RunMode, ScriptError,
    WorkflowId,
};

/// A finished step, as `$steps.<id>`.
#[derive(Debug, Clone)]
pub struct StepData {
    /// Its output items; `json` is the first one.
    pub items: Arc<[Item]>,
}

/// `$run`.
#[derive(Debug, Clone)]
pub struct ScopeRun {
    /// Run ID.
    pub id: RunId,
    /// Run mode.
    pub mode: RunMode,
    /// Start time.
    pub started_at: DateTime<FixedOffset>,
}

/// `$workflow`.
#[derive(Debug, Clone)]
pub struct ScopeWorkflow {
    /// Workflow ID.
    pub id: WorkflowId,
    /// Workflow name.
    pub name: String,
}

/// Every name available to expressions and scripts. Cloning is cheap: data is shared,
/// so an engine can load `$steps` only when used.
#[derive(Debug, Clone)]
pub struct Scope {
    /// `$items`.
    pub items: Arc<[Item]>,
    /// `$index`; also selects `$json`.
    pub index: usize,
    /// `$steps`.
    pub steps: Arc<BTreeMap<String, StepData>>,
    /// `$run`.
    pub run: ScopeRun,
    /// `$workflow`.
    pub workflow: ScopeWorkflow,
    /// `$vars`.
    pub vars: Arc<JsonMap>,
    /// `$now`, in the workflow's time zone.
    pub now: DateTime<FixedOffset>,
    /// An engine must stop with [`crate::ScriptErrorKind::Cancelled`] when this fires.
    pub cancel: CancellationToken,
}

impl Scope {
    /// `$json`: the current item's data, or `None` without input.
    #[must_use]
    pub fn json(&self) -> Option<&JsonMap> {
        self.items.get(self.index).map(|item| &item.json)
    }
}

/// The result of a script.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptOutput {
    /// The returned value.
    pub value: Value,
    /// `console.log` lines, in order.
    pub logs: Vec<LogEntry>,
}

/// Evaluates expressions and scripts in a sandbox without network, file, process, or
/// module access.
#[async_trait]
pub trait ScriptEngine: Send + Sync {
    /// Resolves every `{{ }}` in the strings of `template`, at any depth, under
    /// [`crate::limits::EXPRESSION`]. A string that is exactly one expression keeps the
    /// result's type; in mixed text `null` and `undefined` become empty.
    async fn resolve(&self, template: &Value, scope: &Scope) -> Result<Value, ScriptError>;

    /// Runs a script under [`crate::limits::SCRIPT`].
    async fn run(&self, source: &str, scope: &Scope) -> Result<ScriptOutput, ScriptError>;
}

/// Resolves a step's parameters for the item `scope.index`.
///
/// Only fields with `expressions` are resolved, including fields inside lists; other
/// values and unknown keys are returned as written. Fields marked `once` use the first
/// item. Absent keys get the descriptor's default, which is not resolved.
///
/// # Errors
///
/// Returns the first expression error.
pub async fn resolve_params(
    engine: &dyn ScriptEngine,
    descriptor: &NodeDescriptor,
    params: &Value,
    scope: &Scope,
) -> Result<Value, ScriptError> {
    let Value::Object(params) = params else {
        return Ok(params.clone());
    };
    resolve_object(engine, &descriptor.params, params, scope)
        .await
        .map(Value::Object)
}

async fn resolve_object(
    engine: &dyn ScriptEngine,
    fields: &[ParamField],
    params: &Map<String, Value>,
    scope: &Scope,
) -> Result<Map<String, Value>, ScriptError> {
    let mut out = params.clone();
    for field in fields {
        let Some(value) = params.get(field.key) else {
            if !field.default.is_null() {
                out.insert(field.key.to_owned(), field.default.clone());
            }
            continue;
        };
        let resolved = match (&field.kind, value) {
            _ if field.expressions => {
                if field.once && scope.index != 0 {
                    let first = Scope {
                        index: 0,
                        ..scope.clone()
                    };
                    engine.resolve(value, &first).await?
                } else {
                    engine.resolve(value, scope).await?
                }
            }
            (ParamKind::List(inner), Value::Array(entries)) => {
                let mut list = Vec::with_capacity(entries.len());
                for entry in entries {
                    list.push(match entry {
                        Value::Object(object) => Value::Object(
                            Box::pin(resolve_object(engine, inner, object, scope)).await?,
                        ),
                        other => other.clone(),
                    });
                }
                Value::Array(list)
            }
            _ => continue,
        };
        out.insert(field.key.to_owned(), resolved);
    }
    Ok(out)
}
