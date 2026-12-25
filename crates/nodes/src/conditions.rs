//! The condition evaluator shared by If, Filter, and Switch.

use chrono::{DateTime, NaiveDate, Utc};
use ironpipe_core::{NodeError, ParamField, ParamIssue, ParamKind, SelectOption};
use regex::Regex;
use serde_json::{Value, json};

/// Every condition operator, in the order shown in validation messages.
const OPERATORS: &[&str] = &[
    "equals",
    "not_equals",
    "exists",
    "not_exists",
    "is_empty",
    "is_not_empty",
    "contains",
    "not_contains",
    "starts_with",
    "ends_with",
    "matches",
    "greater",
    "greater_or_equal",
    "less",
    "less_or_equal",
    "before",
    "after",
    "is_true",
    "is_false",
];

const UNARY_OPERATORS: &[&str] = &[
    "exists",
    "not_exists",
    "is_empty",
    "is_not_empty",
    "is_true",
    "is_false",
];

/// A condition that could not be evaluated because of its shape or types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConditionError {
    /// What happened and how to fix it.
    pub message: String,
}

impl ConditionError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    fn with_condition(mut self, index: usize) -> Self {
        self.message = format!("Condition {}: {}", index + 1, self.message);
        self
    }

    /// Turns the failure into a step error for item `index` (zero-based).
    pub(crate) fn into_node_error(self, index: usize) -> NodeError {
        NodeError::new(
            "condition_error",
            format!("Item {}: {}", index + 1, self.message),
        )
    }
}

/// The descriptor fields shared by If, Filter, and each Switch rule.
pub(crate) fn condition_fields() -> Vec<ParamField> {
    vec![
        ParamField::new(
            "mode",
            "Match using",
            ParamKind::Select(vec![
                SelectOption {
                    value: "expression",
                    label: "Expression",
                },
                SelectOption {
                    value: "conditions",
                    label: "Conditions",
                },
            ]),
        )
        .default_value("expression"),
        ParamField::new("condition", "Expression", ParamKind::Text)
            .required()
            .expressions()
            .help(
                "One expression that returns true or false, such as \
                 {{ $json.status === 'open' }}.",
            )
            .show_when("mode", vec![json!("expression")]),
        ParamField::new("conditions", "Conditions", ParamKind::Conditions)
            .required()
            .expressions()
            .help("All or any of these conditions must be true.")
            .show_when("mode", vec![json!("conditions")]),
    ]
}

/// Checks the shared condition parameters under `prefix` (`""` at the top level, or
/// something like `rules[0]` inside a list).
pub(crate) fn validate_condition_params(
    params: &Value,
    prefix: &str,
    issues: &mut Vec<ParamIssue>,
) {
    let path = |key: &str| {
        if prefix.is_empty() {
            key.to_owned()
        } else {
            format!("{prefix}.{key}")
        }
    };
    let Some(obj) = params.as_object() else {
        return;
    };
    let mode = match obj.get("mode") {
        None | Some(Value::Null) => "expression",
        Some(Value::String(s)) if s == "expression" || s == "conditions" => s.as_str(),
        Some(_) => {
            issues.push(ParamIssue::new(
                path("mode"),
                "Choose expression or conditions.",
            ));
            return;
        }
    };
    if mode == "expression" {
        match obj.get("condition") {
            None | Some(Value::Null) => {}
            Some(Value::String(_)) => {}
            Some(_) => issues.push(ParamIssue::new(
                path("condition"),
                "The expression must be text, such as {{ $json.status === 'open' }}.",
            )),
        }
    } else {
        let key = path("conditions");
        match obj.get("conditions") {
            None | Some(Value::Null) => {}
            Some(value) => validate_conditions_value(value, &key, issues),
        }
    }
}

/// Checks a stored `Conditions` value.
pub(crate) fn validate_conditions_value(value: &Value, base: &str, issues: &mut Vec<ParamIssue>) {
    let Some(obj) = value.as_object() else {
        issues.push(ParamIssue::new(
            base,
            "Conditions must be an object with a match and a list of conditions.",
        ));
        return;
    };
    if let Some(m) = obj.get("match") {
        match m {
            Value::String(s) if s == "all" || s == "any" => {}
            _ => issues.push(ParamIssue::new(
                format!("{base}.match"),
                "Choose all or any.",
            )),
        }
    }
    let list = match obj.get("conditions") {
        Some(Value::Array(list)) => list,
        None | Some(Value::Null) => {
            issues.push(ParamIssue::new(base, "Add at least one condition."));
            return;
        }
        Some(_) => {
            issues.push(ParamIssue::new(
                format!("{base}.conditions"),
                "Conditions must be a list.",
            ));
            return;
        }
    };
    if list.is_empty() {
        issues.push(ParamIssue::new(
            format!("{base}.conditions"),
            "Add at least one condition.",
        ));
        return;
    }
    for (i, cond) in list.iter().enumerate() {
        let ipath = format!("{base}.conditions[{i}]");
        let Some(c) = cond.as_object() else {
            issues.push(ParamIssue::new(
                ipath,
                "Each condition must be an object with left, operator, and right.",
            ));
            continue;
        };
        let operator = match c.get("operator") {
            Some(Value::String(s)) if OPERATORS.contains(&s.as_str()) => s.as_str(),
            Some(Value::String(s)) => {
                issues.push(ParamIssue::new(
                    format!("{ipath}.operator"),
                    format!(
                        "Unknown operator {:?}. Choose one of: {}.",
                        s,
                        OPERATORS.join(", ")
                    ),
                ));
                continue;
            }
            None | Some(Value::Null) => {
                issues.push(ParamIssue::new(
                    format!("{ipath}.operator"),
                    "Choose an operator.",
                ));
                continue;
            }
            Some(_) => {
                issues.push(ParamIssue::new(
                    format!("{ipath}.operator"),
                    "The operator must be text.",
                ));
                continue;
            }
        };
        let Some(left) = c.get("left") else {
            issues.push(ParamIssue::new(
                format!("{ipath}.left"),
                "Add the value to compare.",
            ));
            continue;
        };
        let right = if UNARY_OPERATORS.contains(&operator) {
            None
        } else {
            match c.get("right") {
                Some(right) => Some(right),
                None => {
                    issues.push(ParamIssue::new(
                        format!("{ipath}.right"),
                        format!("The {operator} operator needs a value to compare with."),
                    ));
                    continue;
                }
            }
        };
        // Literal values can be checked now; expressions are only known at run time.
        if contains_expression(left) || right.is_some_and(contains_expression) {
            continue;
        }
        if let Err(error) = evaluate_condition(left, operator, right) {
            issues.push(ParamIssue::new(ipath, error.message));
        }
    }
}

/// Evaluates the shared condition parameters for one item.
pub(crate) fn evaluate_condition_params(params: &Value) -> Result<bool, ConditionError> {
    let Some(obj) = params.as_object() else {
        return Err(ConditionError::new(
            "The step settings must be an object. Check the step in the editor.",
        ));
    };
    let mode = match obj.get("mode") {
        None | Some(Value::Null) => "expression",
        Some(Value::String(s)) => s.as_str(),
        Some(_) => {
            return Err(ConditionError::new(
                "Match using must be expression or conditions.",
            ));
        }
    };
    match mode {
        "expression" => evaluate_expression(obj.get("condition")),
        "conditions" => {
            let value = obj.get("conditions").ok_or_else(|| {
                ConditionError::new("Add a condition or switch to an expression.")
            })?;
            evaluate_conditions(value)
        }
        other => Err(ConditionError::new(format!(
            "Unknown condition mode {other:?}. Choose expression or conditions."
        ))),
    }
}

fn evaluate_expression(value: Option<&Value>) -> Result<bool, ConditionError> {
    match value {
        Some(Value::Bool(result)) => Ok(*result),
        Some(Value::String(text)) => {
            if text.trim().is_empty() {
                Err(ConditionError::new(
                    "Enter an expression that returns true or false, such as \
                     {{ $json.status === 'open' }}.",
                ))
            } else {
                Err(ConditionError::new(format!(
                    "The expression returned the text {text:?} instead of true or false. \
                     Write a comparison that returns true or false, such as \
                     {{{{ $json.status === 'open' }}}}."
                )))
            }
        }
        None | Some(Value::Null) => Err(ConditionError::new(
            "The expression returned nothing. Write a comparison that returns true or \
             false, such as {{ $json.status === 'open' }}.",
        )),
        Some(other) => Err(ConditionError::new(format!(
            "The expression returned {} instead of true or false. Write a comparison that \
             returns true or false, such as {{{{ $json.status === 'open' }}}}.",
            type_name(other)
        ))),
    }
}

/// Evaluates a stored `Conditions` value.
pub(crate) fn evaluate_conditions(value: &Value) -> Result<bool, ConditionError> {
    let Some(obj) = value.as_object() else {
        return Err(ConditionError::new(
            "Conditions must be an object with a match and a list of conditions.",
        ));
    };
    let match_all = match obj.get("match") {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) if s == "all" => true,
        Some(Value::String(s)) if s == "any" => false,
        Some(_) => return Err(ConditionError::new("Match must be all or any.")),
    };
    let list = obj
        .get("conditions")
        .and_then(Value::as_array)
        .ok_or_else(|| ConditionError::new("Add at least one condition."))?;
    if list.is_empty() {
        return Err(ConditionError::new("Add at least one condition."));
    }
    if match_all {
        for (i, cond) in list.iter().enumerate() {
            if !evaluate_condition_entry(cond).map_err(|e| e.with_condition(i))? {
                return Ok(false);
            }
        }
        Ok(true)
    } else {
        for (i, cond) in list.iter().enumerate() {
            if evaluate_condition_entry(cond).map_err(|e| e.with_condition(i))? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn evaluate_condition_entry(cond: &Value) -> Result<bool, ConditionError> {
    let Some(c) = cond.as_object() else {
        return Err(ConditionError::new(
            "Each condition must be an object with left, operator, and right.",
        ));
    };
    let operator = match c.get("operator") {
        Some(Value::String(s)) => s.as_str(),
        None | Some(Value::Null) => return Err(ConditionError::new("Choose an operator.")),
        Some(_) => return Err(ConditionError::new("The operator must be text.")),
    };
    if !OPERATORS.contains(&operator) {
        return Err(ConditionError::new(format!(
            "Unknown operator {operator:?}. Choose one of: {}.",
            OPERATORS.join(", ")
        )));
    }
    let left = c
        .get("left")
        .ok_or_else(|| ConditionError::new("Add the value to compare."))?;
    let right = if UNARY_OPERATORS.contains(&operator) {
        None
    } else {
        Some(c.get("right").ok_or_else(|| {
            ConditionError::new(format!(
                "The {operator} operator needs a value to compare with."
            ))
        })?)
    };
    evaluate_condition(left, operator, right)
}

/// Evaluates one comparison.
pub(crate) fn evaluate_condition(
    left: &Value,
    operator: &str,
    right: Option<&Value>,
) -> Result<bool, ConditionError> {
    let need_right = || {
        right.ok_or_else(|| {
            ConditionError::new(format!(
                "The {operator} operator needs a value to compare with."
            ))
        })
    };
    match operator {
        "equals" => compare_equality(left, need_right()?, false),
        "not_equals" => compare_equality(left, need_right()?, true),
        "exists" => Ok(!left.is_null()),
        "not_exists" => Ok(left.is_null()),
        "is_empty" => Ok(is_empty(left)),
        "is_not_empty" => Ok(!is_empty(left)),
        "contains" => contains(left, need_right()?, false),
        "not_contains" => contains(left, need_right()?, true),
        "starts_with" => text_pair(left, right, operator, |text, part| text.starts_with(part)),
        "ends_with" => text_pair(left, right, operator, |text, part| text.ends_with(part)),
        "matches" => matches_pattern(left, need_right()?),
        "greater" => compare_numbers(left, need_right()?, operator, |a, b| a > b),
        "greater_or_equal" => compare_numbers(left, need_right()?, operator, |a, b| a >= b),
        "less" => compare_numbers(left, need_right()?, operator, |a, b| a < b),
        "less_or_equal" => compare_numbers(left, need_right()?, operator, |a, b| a <= b),
        "before" => compare_dates(left, need_right()?, operator, |a, b| a < b),
        "after" => compare_dates(left, need_right()?, operator, |a, b| a > b),
        "is_true" => match left {
            Value::Bool(value) => Ok(*value),
            _ => Err(bool_error(operator, "left", left)),
        },
        "is_false" => match left {
            Value::Bool(value) => Ok(!*value),
            _ => Err(bool_error(operator, "left", left)),
        },
        other => Err(ConditionError::new(format!(
            "Unknown operator {other:?}. Choose one of: {}.",
            OPERATORS.join(", ")
        ))),
    }
}

/// Deep equality where numbers compare numerically and types never convert.
pub(crate) fn values_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::String(a), Value::String(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => numbers_equal(a, b),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| values_equal(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, v)| b.get(key).is_some_and(|w| values_equal(v, w)))
        }
        _ => false,
    }
}

fn numbers_equal(a: &serde_json::Number, b: &serde_json::Number) -> bool {
    if let (Some(x), Some(y)) = (a.as_i64(), b.as_i64()) {
        return x == y;
    }
    if let (Some(x), Some(y)) = (a.as_u64(), b.as_u64()) {
        return x == y;
    }
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

fn compare_equality(left: &Value, right: &Value, negate: bool) -> Result<bool, ConditionError> {
    let operator = if negate { "not_equals" } else { "equals" };
    if left.is_null() && right.is_null() {
        return Ok(!negate);
    }
    if left.is_null() {
        return Err(ConditionError::new(format!(
            "The left value is missing (null), so {operator} cannot compare it with {}. \
             Check the field exists with exists or is_empty, or give it a default value \
             first.",
            type_name(right)
        )));
    }
    if right.is_null() {
        return Err(ConditionError::new(format!(
            "The right value is missing (null), so {operator} cannot compare it with {}. \
             Check the field exists with exists or is_empty, or give it a default value \
             first.",
            type_name(left)
        )));
    }
    if !same_type(left, right) {
        return Err(ConditionError::new(format!(
            "Cannot compare {} with {} using {operator}. Make both sides the same type, \
             for example by converting a number to text with String(...) or text to a \
             number with Number(...).",
            type_name(left),
            type_name(right)
        )));
    }
    Ok(values_equal(left, right) != negate)
}

fn same_type(left: &Value, right: &Value) -> bool {
    matches!(
        (left, right),
        (Value::Bool(_), Value::Bool(_))
            | (Value::Number(_), Value::Number(_))
            | (Value::String(_), Value::String(_))
            | (Value::Array(_), Value::Array(_))
            | (Value::Object(_), Value::Object(_))
            | (Value::Null, Value::Null)
    )
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "an empty value (null)",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(list) => list.is_empty(),
        Value::Object(map) => map.is_empty(),
        Value::Bool(_) | Value::Number(_) => false,
    }
}

fn contains(left: &Value, right: &Value, negate: bool) -> Result<bool, ConditionError> {
    let operator = if negate { "not_contains" } else { "contains" };
    let found = match left {
        Value::String(text) => match right {
            Value::String(part) => text.contains(part),
            _ => {
                return Err(ConditionError::new(format!(
                    "{operator} on text needs text on the right side, but it is {}. \
                     Convert it to text with String(...).",
                    type_name(right)
                )));
            }
        },
        Value::Array(list) => list.iter().any(|item| values_equal(item, right)),
        _ => {
            return Err(ConditionError::new(format!(
                "{operator} works on text and lists, but the left value is {}. Convert it \
                 to text with String(...) or use equals.",
                type_name(left)
            )));
        }
    };
    Ok(found != negate)
}

fn text_pair(
    left: &Value,
    right: Option<&Value>,
    operator: &str,
    test: fn(&str, &str) -> bool,
) -> Result<bool, ConditionError> {
    let Some(Value::String(left)) = Some(left) else {
        return Err(text_error(operator, "left", left));
    };
    let right = right.ok_or_else(|| {
        ConditionError::new(format!(
            "The {operator} operator needs text to compare with."
        ))
    })?;
    let Value::String(right) = right else {
        return Err(text_error(operator, "right", right));
    };
    Ok(test(left, right))
}

fn text_error(operator: &str, side: &str, value: &Value) -> ConditionError {
    if value.is_null() {
        ConditionError::new(format!(
            "The {side} value is missing (null), but {operator} needs text. Check the field \
             exists or give it a default value first."
        ))
    } else {
        ConditionError::new(format!(
            "{operator} compares text, but the {side} value is {}. Convert it to text \
             with String(...), or use equals for other types.",
            type_name(value)
        ))
    }
}

fn matches_pattern(left: &Value, right: &Value) -> Result<bool, ConditionError> {
    let Value::String(text) = left else {
        return Err(text_error("matches", "left", left));
    };
    let Value::String(pattern) = right else {
        return Err(text_error("matches", "right", right));
    };
    let regex = Regex::new(pattern).map_err(|error| {
        ConditionError::new(format!(
            "The pattern {pattern:?} is not a valid regular expression: {error}. Fix the \
             pattern on the right side."
        ))
    })?;
    Ok(regex.is_match(text))
}

fn compare_numbers(
    left: &Value,
    right: &Value,
    operator: &str,
    test: fn(f64, f64) -> bool,
) -> Result<bool, ConditionError> {
    let a = number(left, operator, "left")?;
    let b = number(right, operator, "right")?;
    Ok(test(a, b))
}

fn number(value: &Value, operator: &str, side: &str) -> Result<f64, ConditionError> {
    match value {
        Value::Number(n) => n.as_f64().ok_or_else(|| {
            ConditionError::new(format!("The {side} number is too large to compare."))
        }),
        _ if value.is_null() => Err(ConditionError::new(format!(
            "The {side} value is missing (null), but {operator} compares numbers. Check the \
             field exists or give it a default value first."
        ))),
        _ => Err(ConditionError::new(format!(
            "{operator} compares numbers, but the {side} value is {}. Convert it to a \
             number with Number(...), or use equals for other types.",
            type_name(value)
        ))),
    }
}

fn compare_dates(
    left: &Value,
    right: &Value,
    operator: &str,
    test: fn(DateTime<Utc>, DateTime<Utc>) -> bool,
) -> Result<bool, ConditionError> {
    let a = instant(left, operator, "left")?;
    let b = instant(right, operator, "right")?;
    Ok(test(a, b))
}

fn instant(value: &Value, operator: &str, side: &str) -> Result<DateTime<Utc>, ConditionError> {
    let Some(text) = value.as_str() else {
        if value.is_null() {
            return Err(ConditionError::new(format!(
                "The {side} value is missing (null), but {operator} compares dates. Check \
                 the field exists or give it a default value first."
            )));
        }
        return Err(ConditionError::new(format!(
            "{operator} compares dates in ISO 8601 text with a time zone, but the {side} \
             value is {}. Convert it to text such as 2026-01-01T09:00:00Z.",
            type_name(value)
        )));
    };
    if let Ok(parsed) = DateTime::parse_from_rfc3339(text) {
        return Ok(parsed.with_timezone(&Utc));
    }
    if let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d")
        && let Some(midnight) = date.and_hms_opt(0, 0, 0)
    {
        return Ok(midnight.and_utc());
    }
    Err(ConditionError::new(format!(
        "The {side} value {text:?} is not a date. Use ISO 8601 text with a time zone, \
         such as 2026-01-01T09:00:00Z or 2026-01-01T09:00:00-04:00, or a date such as \
         2026-01-01."
    )))
}

fn bool_error(operator: &str, side: &str, value: &Value) -> ConditionError {
    if value.is_null() {
        ConditionError::new(format!(
            "The {side} value is missing (null), but {operator} checks true or false. \
             Check the field exists or give it a default value first."
        ))
    } else {
        ConditionError::new(format!(
            "{operator} checks true or false, but the {side} value is {}. Convert it to \
             a boolean first, or use equals.",
            type_name(value)
        ))
    }
}

fn contains_expression(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains("{{") || text.contains("}}"),
        Value::Array(list) => list.iter().any(contains_expression),
        Value::Object(map) => map.values().any(contains_expression),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn eval(left: Value, operator: &str, right: Value) -> Result<bool, ConditionError> {
        evaluate_condition(&left, operator, Some(&right))
    }

    #[test]
    fn equality_never_converts_types() {
        assert!(eval(json!("a"), "equals", json!("a")).unwrap());
        assert!(!eval(json!("a"), "equals", json!("b")).unwrap());
        assert!(eval(json!(1), "equals", json!(1)).unwrap());
        assert!(eval(json!(1), "not_equals", json!(2)).unwrap());
        assert!(eval(json!(null), "equals", json!(null)).unwrap());
        assert!(eval(json!(true), "not_equals", json!(false)).unwrap());
        let error = eval(json!("5"), "equals", json!(5)).unwrap_err();
        assert!(error.message.contains("Cannot compare text with a number"));
        assert!(error.message.contains("Make both sides the same type"));
        assert!(eval(json!([1, 2]), "equals", json!([1, 2])).unwrap());
        assert!(eval(json!({"a": 1}), "equals", json!({"a": 1})).unwrap());
    }

    #[test]
    fn missing_and_null_values_explain_the_fix() {
        let error = eval(json!(null), "equals", json!("open")).unwrap_err();
        assert!(error.message.contains("missing (null)"));
        assert!(error.message.contains("exists"));
        let error = eval(json!("open"), "equals", json!(null)).unwrap_err();
        assert!(error.message.contains("missing (null)"));
        assert!(eval(json!(null), "exists", json!(null)).is_ok());
        assert!(!eval(json!(null), "exists", json!(null)).unwrap());
        assert!(eval(json!(null), "not_exists", json!(null)).unwrap());
        assert!(eval(json!(0), "exists", json!(null)).unwrap());
    }

    #[test]
    fn empty_checks() {
        assert!(eval(json!(null), "is_empty", json!(null)).unwrap());
        assert!(eval(json!("   "), "is_empty", json!(null)).unwrap());
        assert!(eval(json!([]), "is_empty", json!(null)).unwrap());
        assert!(eval(json!({}), "is_empty", json!(null)).unwrap());
        assert!(!eval(json!(0), "is_empty", json!(null)).unwrap());
        assert!(eval(json!("x"), "is_not_empty", json!(null)).unwrap());
    }

    #[test]
    fn text_operators_and_lists() {
        assert!(eval(json!("hello world"), "contains", json!("world")).unwrap());
        assert!(eval(json!("hello"), "not_contains", json!("x")).unwrap());
        assert!(eval(json!("hello"), "starts_with", json!("he")).unwrap());
        assert!(eval(json!("hello"), "ends_with", json!("lo")).unwrap());
        assert!(eval(json!("abc123"), "matches", json!("^[a-z]+\\d+$")).unwrap());
        assert!(eval(json!(["a", "b"]), "contains", json!("b")).unwrap());
        assert!(!eval(json!(["a", "b"]), "contains", json!(1)).unwrap());
        assert!(eval(json!(["a", "b"]), "not_contains", json!("c")).unwrap());
        let error = eval(json!(5), "contains", json!("a")).unwrap_err();
        assert!(error.message.contains("works on text and lists"));
        let error = eval(json!("abc"), "contains", json!(5)).unwrap_err();
        assert!(error.message.contains("needs text"));
        let error = eval(json!("abc"), "starts_with", json!(5)).unwrap_err();
        assert!(error.message.contains("compares text"));
        let error = eval(json!("abc"), "matches", json!("(")).unwrap_err();
        assert!(error.message.contains("not a valid regular expression"));
        let error = eval(json!(5), "matches", json!(".")).unwrap_err();
        assert!(error.message.contains("compares text"));
    }

    #[test]
    fn number_comparisons_never_convert_text() {
        assert!(eval(json!(5), "greater", json!(3)).unwrap());
        assert!(eval(json!(5), "greater_or_equal", json!(5)).unwrap());
        assert!(eval(json!(3), "less", json!(5)).unwrap());
        assert!(eval(json!(3), "less_or_equal", json!(3)).unwrap());
        assert!(eval(json!(5), "equals", json!(5.0)).unwrap());
        let error = eval(json!("5"), "greater", json!(3)).unwrap_err();
        assert!(error.message.contains("compares numbers"));
        assert!(error.message.contains("Number(...)"));
        let error = eval(json!(5), "less", json!("3")).unwrap_err();
        assert!(error.message.contains("right value is text"));
        let error = eval(json!(null), "greater", json!(3)).unwrap_err();
        assert!(error.message.contains("missing (null)"));
    }

    #[test]
    fn dates_compare_instants_across_time_zones() {
        let utc = json!("2026-01-01T08:00:00Z");
        let plus_two = json!("2026-01-01T10:00:00+02:00");
        assert!(eval(utc.clone(), "before", json!("2026-01-01T09:00:00Z")).unwrap());
        assert!(!eval(plus_two.clone(), "after", json!("2026-01-01T08:30:00Z")).unwrap());
        assert!(eval(plus_two.clone(), "after", json!("2026-01-01T07:59:59Z")).unwrap());
        assert!(eval(json!("2026-01-01"), "before", json!("2026-01-01T00:00:01Z")).unwrap());
        assert!(eval(plus_two, "before", json!("2026-01-01T09:00:00-01:00")).unwrap());
        let error = eval(json!("2026-01-01T09:00:00"), "before", utc.clone()).unwrap_err();
        assert!(error.message.contains("not a date"));
        assert!(error.message.contains("time zone"));
        let error = eval(json!(5), "after", utc).unwrap_err();
        assert!(error.message.contains("compares dates"));
    }

    #[test]
    fn boolean_operators() {
        assert!(eval(json!(true), "is_true", json!(null)).unwrap());
        assert!(!eval(json!(false), "is_true", json!(null)).unwrap());
        assert!(eval(json!(false), "is_false", json!(null)).unwrap());
        let error = eval(json!("true"), "is_true", json!(null)).unwrap_err();
        assert!(error.message.contains("checks true or false"));
    }

    #[test]
    fn conditions_join_with_all_or_any_and_are_validated() {
        let all = json!({
            "match": "all",
            "conditions": [
                {"left": 2, "operator": "greater", "right": 1},
                {"left": "a", "operator": "equals", "right": "a"}
            ]
        });
        assert!(evaluate_conditions(&all).unwrap());
        let any = json!({
            "match": "any",
            "conditions": [
                {"left": 2, "operator": "greater", "right": 5},
                {"left": "a", "operator": "equals", "right": "a"}
            ]
        });
        assert!(evaluate_conditions(&any).unwrap());
        let empty = json!({"match": "all", "conditions": []});
        assert!(evaluate_conditions(&empty).is_err());
        let mut issues = Vec::new();
        validate_conditions_value(&empty, "conditions", &mut issues);
        assert_eq!(issues.len(), 1);
        let unknown = json!({"match": "all", "conditions": [
            {"left": 1, "operator": "like", "right": 1}
        ]});
        let mut issues = Vec::new();
        validate_conditions_value(&unknown, "conditions", &mut issues);
        assert!(issues[0].message.contains("Unknown operator"));
        let wrong_types = json!({"match": "all", "conditions": [
            {"left": "5", "operator": "greater", "right": 3}
        ]});
        let mut issues = Vec::new();
        validate_conditions_value(&wrong_types, "conditions", &mut issues);
        assert!(issues[0].message.contains("compares numbers"));
        let expression = json!({"match": "all", "conditions": [
            {"left": "{{ $json.count }}", "operator": "greater", "right": 3}
        ]});
        let mut issues = Vec::new();
        validate_conditions_value(&expression, "conditions", &mut issues);
        assert!(issues.is_empty());
        let missing_right = json!({"conditions": [
            {"left": 1, "operator": "equals"}
        ]});
        let mut issues = Vec::new();
        validate_conditions_value(&missing_right, "conditions", &mut issues);
        assert!(issues[0].path.ends_with("right"));
    }

    #[test]
    fn condition_mode_reports_expression_types() {
        let params = json!({"mode": "expression", "condition": true});
        assert!(evaluate_condition_params(&params).unwrap());
        let params = json!({"mode": "expression", "condition": "yes"});
        let error = evaluate_condition_params(&params).unwrap_err();
        assert!(error.message.contains("instead of true or false"));
        let params = json!({"mode": "conditions", "conditions": {
            "match": "all",
            "conditions": [{"left": 1, "operator": "equals", "right": 1}]
        }});
        assert!(evaluate_condition_params(&params).unwrap());
    }
}
