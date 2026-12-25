//! Checks the meaning of a parsed workflow.

use std::collections::{HashMap, HashSet, VecDeque};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    ERROR_PORT, FORMAT_VERSION, NodeGroup, NodeRegistry, OnError, ParamField, ParamKind, Workflow,
    limits::MAX_ATTEMPTS,
};

/// One validation problem, in the shape of the API's error issues.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    /// JSON path, such as `nodes[1].params.url`.
    pub path: String,
    /// The step concerned.
    pub node_id: Option<String>,
    /// What is wrong and how to fix it.
    pub message: String,
}

/// Every problem of a workflow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ValidationReport {
    /// Problems that block publishing and running.
    pub errors: Vec<Issue>,
    /// Problems worth showing that block nothing.
    pub warnings: Vec<Issue>,
}

impl ValidationReport {
    /// Whether there are no errors.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }

    fn error(
        &mut self,
        path: impl Into<String>,
        node_id: Option<&str>,
        message: impl Into<String>,
    ) {
        self.errors.push(Issue {
            path: path.into(),
            node_id: node_id.map(str::to_owned),
            message: message.into(),
        });
    }
}

fn valid_node_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_lowercase)
        && bytes.len() <= 64
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
}

/// Validates a workflow against the registered steps and returns all problems at once.
#[must_use]
pub fn validate(workflow: &Workflow, registry: &NodeRegistry) -> ValidationReport {
    let mut report = ValidationReport::default();
    if workflow.format != FORMAT_VERSION {
        report.error("format", None, format!("Use format {FORMAT_VERSION}."));
    }
    if workflow.name.trim().is_empty() {
        report.error("name", None, "Enter a name.");
    }
    let timezone = &workflow.settings.timezone;
    if timezone.parse::<chrono_tz::Tz>().is_err() {
        report.error(
            "settings.timezone",
            None,
            format!("{timezone:?} is not a time zone. Use a name such as Europe/Madrid."),
        );
    }

    // The first step with an ID wins; duplicates are reported.
    let mut index: HashMap<&str, usize> = HashMap::new();
    let mut outputs: Vec<Option<Vec<String>>> = Vec::with_capacity(workflow.nodes.len());
    let mut inputs: Vec<Option<Vec<&str>>> = Vec::with_capacity(workflow.nodes.len());
    let mut triggers = Vec::new();

    for (i, spec) in workflow.nodes.iter().enumerate() {
        let id = Some(spec.id.as_str());
        let path = format!("nodes[{i}]");
        if !valid_node_id(&spec.id) {
            report.error(
                format!("{path}.id"),
                id,
                "Use a lowercase letter, then up to 63 lowercase letters, digits, or \
                 underscores.",
            );
        }
        if index.contains_key(spec.id.as_str()) {
            report.error(
                format!("{path}.id"),
                id,
                format!("The ID {:?} is used twice.", spec.id),
            );
        } else {
            index.insert(&spec.id, i);
        }
        if !(1..=MAX_ATTEMPTS).contains(&spec.retry.max_attempts) {
            report.error(
                format!("{path}.retry.max_attempts"),
                id,
                format!("Use 1 to {MAX_ATTEMPTS} attempts."),
            );
        }
        let Some(node) = registry.get(&spec.node_type, spec.type_version) else {
            report.error(
                format!("{path}.type"),
                id,
                format!(
                    "Unknown step type {:?} version {}.",
                    spec.node_type, spec.type_version
                ),
            );
            outputs.push(None);
            inputs.push(None);
            continue;
        };
        let descriptor = node.descriptor();
        if descriptor.group == NodeGroup::Trigger {
            triggers.push(i);
        }
        if let Value::Object(params) = &spec.params {
            check_required(
                &descriptor.params,
                params,
                &format!("{path}.params"),
                &spec.id,
                &mut report,
            );
            for issue in node.validate(&spec.params) {
                let full = if issue.path.is_empty() {
                    format!("{path}.params")
                } else {
                    format!("{path}.params.{}", issue.path)
                };
                report.error(full, id, issue.message);
            }
        } else {
            report.error(
                format!("{path}.params"),
                id,
                "Parameters must be an object.",
            );
        }
        let mut names = node.outputs(&spec.params);
        if spec.on_error == OnError::ErrorOutput {
            names.push(ERROR_PORT.to_owned());
        }
        outputs.push(Some(names));
        inputs.push(Some(descriptor.inputs.clone()));
    }

    let mut next: Vec<Vec<usize>> = vec![Vec::new(); workflow.nodes.len()];
    let mut seen = HashSet::new();
    for (i, edge) in workflow.edges.iter().enumerate() {
        let path = format!("edges[{i}]");
        if !seen.insert(edge) {
            report.error(path.clone(), None, "This connection appears twice.");
            continue;
        }
        let from = index.get(edge.from.as_str()).copied();
        let to = index.get(edge.to.as_str()).copied();
        if from.is_none() {
            report.error(
                format!("{path}.from"),
                None,
                format!("There is no step {:?}.", edge.from),
            );
        }
        if to.is_none() {
            report.error(
                format!("{path}.to"),
                None,
                format!("There is no step {:?}.", edge.to),
            );
        }
        if let Some(names) = from.and_then(|n| outputs[n].as_ref())
            && !names.contains(&edge.output)
        {
            report.error(
                format!("{path}.output"),
                Some(&edge.from),
                format!("The step has no output {:?}.", edge.output),
            );
        }
        if let Some(n) = to {
            if triggers.contains(&n) {
                report.error(
                    format!("{path}.to"),
                    Some(&edge.to),
                    "A trigger cannot have incoming connections.",
                );
            } else if let Some(names) = &inputs[n]
                && !names.contains(&edge.input.as_str())
            {
                report.error(
                    format!("{path}.input"),
                    Some(&edge.to),
                    format!("The step has no input {:?}.", edge.input),
                );
            }
        }
        if let (Some(from), Some(to)) = (from, to) {
            next[from].push(to);
        }
    }

    check_cycles(workflow, &next, &mut report);

    if triggers.is_empty() {
        report.error("nodes", None, "Add a trigger to start the workflow.");
    }
    let mut reached = vec![false; workflow.nodes.len()];
    let mut queue: VecDeque<usize> = triggers.into_iter().collect();
    while let Some(n) = queue.pop_front() {
        if !std::mem::replace(&mut reached[n], true) {
            queue.extend(&next[n]);
        }
    }
    for (i, spec) in workflow.nodes.iter().enumerate() {
        if !reached[i] {
            report.warnings.push(Issue {
                path: format!("nodes[{i}]"),
                node_id: Some(spec.id.clone()),
                message: "No trigger reaches this step, so it never runs.".into(),
            });
        }
    }
    report
}

/// Reports one error naming the steps in or between cycles. Iterative, so long chains
/// cannot overflow the stack.
fn check_cycles(workflow: &Workflow, next: &[Vec<usize>], report: &mut ValidationReport) {
    let count = next.len();
    let mut previous: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (from, targets) in next.iter().enumerate() {
        for &to in targets {
            previous[to].push(from);
        }
    }
    // Peel steps without a predecessor, then steps without a successor.
    let mut alive = vec![true; count];
    for (forward, backward) in [(next, &previous[..]), (&previous[..], next)] {
        let mut degree: Vec<usize> = (0..count)
            .map(|n| backward[n].iter().filter(|&&m| alive[m]).count())
            .collect();
        let mut queue: Vec<usize> = (0..count).filter(|&n| alive[n] && degree[n] == 0).collect();
        while let Some(n) = queue.pop() {
            alive[n] = false;
            for &m in &forward[n] {
                if alive[m] {
                    degree[m] -= 1;
                    if degree[m] == 0 {
                        queue.push(m);
                    }
                }
            }
        }
    }
    let ids: Vec<&str> = (0..count)
        .filter(|&n| alive[n])
        .map(|n| workflow.nodes[n].id.as_str())
        .collect();
    if let Some(first) = ids.first() {
        report.error(
            "edges",
            Some(first),
            format!(
                "The connections form a loop through: {}. Remove one of them.",
                ids.join(", ")
            ),
        );
    }
}

fn is_blank(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(list) => list.is_empty(),
        _ => false,
    }
}

/// Recursion is bounded by the nesting of the descriptor, not of the input.
fn check_required(
    fields: &[ParamField],
    params: &Map<String, Value>,
    path: &str,
    node_id: &str,
    report: &mut ValidationReport,
) {
    for field in fields {
        if let Some(condition) = &field.show_when {
            let other = params.get(condition.key).or_else(|| {
                fields
                    .iter()
                    .find(|f| f.key == condition.key)
                    .map(|f| &f.default)
            });
            if !other.is_some_and(|value| condition.equals.contains(value)) {
                continue;
            }
        }
        let value = params.get(field.key).unwrap_or(&field.default);
        if field.required && is_blank(value) {
            report.error(
                format!("{path}.{}", field.key),
                Some(node_id),
                format!("Enter a value for {}.", field.label),
            );
        }
        if let (ParamKind::List(inner), Value::Array(entries)) = (&field.kind, value) {
            for (i, entry) in entries.iter().enumerate() {
                let path = format!("{path}.{}[{i}]", field.key);
                match entry {
                    Value::Object(object) => {
                        check_required(inner, object, &path, node_id, report);
                    }
                    _ => report.error(path, Some(node_id), "Each entry must be an object."),
                }
            }
        }
    }
}
