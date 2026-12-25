use std::collections::HashMap;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::{Scope, ScriptEngine, ScriptError, ScriptErrorKind, ScriptOutput};

/// A script engine without JavaScript.
///
/// It knows results registered for exact sources, JSON literals, and dot paths from the
/// documented names, such as `$json.user.name`, `$items.0`, or `$steps.fetch.json.id`.
/// A missing key is `null`. A script is a registered source or `return <expression>`.
/// Templates end at the first `}}`, so expressions cannot contain it.
#[derive(Debug, Default)]
pub struct FakeScriptEngine {
    results: HashMap<String, Result<ScriptOutput, ScriptError>>,
}

impl FakeScriptEngine {
    /// An engine with no registered results.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers the value of an expression or script.
    #[must_use]
    pub fn with_value(self, source: &str, value: Value) -> Self {
        self.with_result(
            source,
            Ok(ScriptOutput {
                value,
                logs: Vec::new(),
            }),
        )
    }

    /// Registers the outcome of an expression or script.
    #[must_use]
    pub fn with_result(mut self, source: &str, result: Result<ScriptOutput, ScriptError>) -> Self {
        self.results.insert(source.trim().to_owned(), result);
        self
    }

    fn eval(&self, source: &str, scope: &Scope) -> Result<ScriptOutput, ScriptError> {
        if scope.cancel.is_cancelled() {
            return Err(ScriptError::new(ScriptErrorKind::Cancelled, "cancelled"));
        }
        let source = source.trim();
        if let Some(result) = self.results.get(source) {
            return result.clone();
        }
        let value = serde_json::from_str(source)
            .ok()
            .or_else(|| lookup(source, scope))
            .ok_or_else(|| {
                ScriptError::new(
                    ScriptErrorKind::Runtime,
                    format!("the fake script engine cannot evaluate {source:?}"),
                )
            })?;
        Ok(ScriptOutput {
            value,
            logs: Vec::new(),
        })
    }

    fn template(&self, text: &str, scope: &Scope) -> Result<Value, ScriptError> {
        if let Some(inner) = text
            .strip_prefix("{{")
            .and_then(|t| t.strip_suffix("}}"))
            .filter(|t| !t.contains("}}"))
        {
            return Ok(self.eval(inner, scope)?.value);
        }
        let mut out = String::new();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once("{{") {
            let Some((source, tail)) = after.split_once("}}") else {
                return Err(ScriptError::new(
                    ScriptErrorKind::Syntax,
                    "missing closing }}",
                ));
            };
            out.push_str(before);
            match self.eval(source, scope)?.value {
                Value::Null => {}
                Value::String(s) => out.push_str(&s),
                other => out.push_str(&other.to_string()),
            }
            rest = tail;
        }
        out.push_str(rest);
        Ok(Value::String(out))
    }

    fn walk(&self, value: &Value, scope: &Scope) -> Result<Value, ScriptError> {
        Ok(match value {
            Value::String(text) if text.contains("{{") => self.template(text, scope)?,
            Value::Array(list) => Value::Array(
                list.iter()
                    .map(|v| self.walk(v, scope))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(k, v)| Ok((k.clone(), self.walk(v, scope)?)))
                    .collect::<Result<_, ScriptError>>()?,
            ),
            other => other.clone(),
        })
    }
}

fn lookup(path: &str, scope: &Scope) -> Option<Value> {
    let mut parts = path.split('.');
    let root = match parts.next()? {
        "$json" => json!(scope.json()),
        "$items" => Value::Array(scope.items.iter().map(|i| json!(i.json)).collect()),
        "$index" => json!(scope.index),
        "$steps" => Value::Object(
            scope
                .steps
                .iter()
                .map(|(id, step)| {
                    let items: Vec<_> = step.items.iter().map(|i| &i.json).collect();
                    let first = items.first();
                    (id.clone(), json!({ "json": first, "items": items }))
                })
                .collect(),
        ),
        "$run" => json!({
            "id": scope.run.id,
            "mode": scope.run.mode,
            "started_at": scope.run.started_at.to_rfc3339(),
        }),
        "$workflow" => json!({ "id": scope.workflow.id, "name": scope.workflow.name }),
        "$vars" => json!(*scope.vars),
        "$now" => json!(scope.now.to_rfc3339()),
        _ => return None,
    };
    Some(parts.fold(root, |value, part| {
        let found = match &value {
            Value::Object(map) => map.get(part),
            Value::Array(list) => part.parse::<usize>().ok().and_then(|i| list.get(i)),
            _ => None,
        };
        found.cloned().unwrap_or(Value::Null)
    }))
}

#[async_trait]
impl ScriptEngine for FakeScriptEngine {
    async fn resolve(&self, template: &Value, scope: &Scope) -> Result<Value, ScriptError> {
        self.walk(template, scope)
    }

    async fn run(&self, source: &str, scope: &Scope) -> Result<ScriptOutput, ScriptError> {
        let source = source.trim();
        if self.results.contains_key(source) {
            return self.eval(source, scope);
        }
        let expression = source
            .strip_prefix("return ")
            .map_or(source, |s| s.trim_end_matches(';'));
        self.eval(expression, scope)
    }
}
