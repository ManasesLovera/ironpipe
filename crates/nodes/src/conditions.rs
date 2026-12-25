//! The condition evaluator shared by If, Filter, and Switch.

use chrono::{DateTime, NaiveDate, Utc};
use ironpipe_core::{NodeError, ParamIssue};
use serde_json::{Map, Value};

/// Operators that accept any value type and do not require `right`.
const UNARY_ANY_OPERATORS: &[&str] = &["exists", "not_exists", "is_empty", "is_not_empty"];

/// Operators that accept any value type and compare `left` and `right`.
const BINARY_ANY_OPERATORS: &[&str] = &["equals", "not_equals"];

/// Text (and for `contains`/`not_contains`, list) operators.
const TEXT_OPERATORS: &[&str] = &[
    "contains",
    "not_contains",
    "starts_with",
    "ends_with",
    "matches",
];

/// Numeric comparison operators.
const NUMBER_OPERATORS: &[&str] = &["greater", "greater_or_equal", "less", "less_or_equal"];

/// Date comparison operators.
const DATE_OPERATORS: &[&str] = &["before", "after"];

/// Unary boolean operators.
const BOOLEAN_OPERATORS: &[&str] = &["is_true", "is_false"];

/// Path segments that must never be read or written through dot paths.
const FORBIDDEN_PATH_SEGMENTS: &[&str] = &["__proto__", "constructor", "prototype"];

/// Parses and validates a dot path, rejecting empty segments and prototype-polluting keys.
///
/// # Errors
///
/// Returns a [`NodeError`] if the path is empty, has empty segments, or contains
/// `__proto__`, `constructor`, or `prototype`.
pub(crate) fn parse_dot_path(path: &str) -> Result<Vec<&str>, NodeError> {
    if path.trim().is_empty() {
        return Err(NodeError::new(
            "invalid_path",
            "Field path cannot be empty. Enter a dot path such as user.name.",
        ));
    }
    let mut segments = Vec::new();
    for segment in path.split('.') {
        if segment.is_empty() {
            return Err(NodeError::new(
                "invalid_path",
                format!("Field path {path:?} has an empty segment. Remove extra dots."),
            ));
        }
        if FORBIDDEN_PATH_SEGMENTS.contains(&segment) {
            return Err(NodeError::new(
                "forbidden_path",
                format!(
                    "Field path {path:?} uses the forbidden key {segment:?}. \
                     Rename the field to avoid changing object prototypes."
                ),
            ));
        }
        segments.push(segment);
    }
    Ok(segments)
}

/// Validates a dot path for use in `Node::validate`.
pub(crate) fn validate_dot_path(path: &str, issue_path: String) -> Option<ParamIssue> {
    parse_dot_path(path)
        .err()
        .map(|err| ParamIssue::new(issue_path, err.message))
}

/// Checks whether `op` is a known condition operator.
#[must_use]
pub(crate) fn is_known_operator(op: &str) -> bool {
    UNARY_ANY_OPERATORS.contains(&op)
        || BINARY_ANY_OPERATORS.contains(&op)
        || TEXT_OPERATORS.contains(&op)
        || NUMBER_OPERATORS.contains(&op)
        || DATE_OPERATORS.contains(&op)
        || BOOLEAN_OPERATORS.contains(&op)
}

/// Validates the stored shape of a `Conditions` parameter without panicking.
pub(crate) fn validate_conditions(value: &Value, path: &str) -> Vec<ParamIssue> {
    let mut issues = Vec::new();
    let Some(obj) = value.as_object() else {
        issues.push(ParamIssue::new(
            path,
            "Conditions must be an object with match and conditions fields.",
        ));
        return issues;
    };
    if let Some(m) = obj.get("match")
        && !matches!(m.as_str(), Some("all" | "any"))
    {
        issues.push(ParamIssue::new(
            format!("{path}.match"),
            "Match mode must be \"all\" or \"any\".",
        ));
    }
    let Some(list) = obj.get("conditions") else {
        return issues;
    };
    let Some(entries) = list.as_array() else {
        issues.push(ParamIssue::new(
            format!("{path}.conditions"),
            "Conditions list must be an array.",
        ));
        return issues;
    };
    for (i, entry) in entries.iter().enumerate() {
        let entry_path = format!("{path}.conditions[{i}]");
        let Some(cond) = entry.as_object() else {
            issues.push(ParamIssue::new(
                entry_path,
                "Each condition must be an object.",
            ));
            continue;
        };
        match cond.get("operator").and_then(Value::as_str) {
            Some(op) if is_known_operator(op) => {}
            Some(op) => issues.push(ParamIssue::new(
                format!("{entry_path}.operator"),
                format!("Unknown condition operator {op:?}."),
            )),
            None => issues.push(ParamIssue::new(
                format!("{entry_path}.operator"),
                "Choose a condition operator.",
            )),
        }
    }
    issues
}

/// Evaluates a step/rule check supporting either `conditions` or `expression` mode.
///
/// `mode_key` is typically `"mode"` (If/Filter) or `"check"` (Switch).
///
/// # Errors
///
/// Returns a non-retryable [`NodeError`] if the parameters have the wrong shape or a
/// condition compares incompatible types.
pub(crate) fn evaluate_check(
    params: &Map<String, Value>,
    mode_key: &str,
    item_index: usize,
) -> Result<bool, NodeError> {
    let mode = params
        .get(mode_key)
        .and_then(Value::as_str)
        .unwrap_or("conditions");
    match mode {
        "conditions" => {
            let conditions = params.get("conditions").ok_or_else(|| {
                NodeError::new(
                    "invalid_params",
                    format!("Item {item_index}: missing conditions object."),
                )
            })?;
            evaluate_conditions(conditions, item_index)
        }
        "expression" => {
            let value = params.get("condition").unwrap_or(&Value::Null);
            value.as_bool().ok_or_else(|| {
                NodeError::new(
                    "type_mismatch",
                    format!(
                        "Item {item_index}: expression returned {}, expected boolean. \
                         Return true or false from the expression.",
                        value_type_name(value)
                    ),
                )
            })
        }
        other => Err(NodeError::new(
            "invalid_params",
            format!("Unknown check mode {other:?}. Use \"conditions\" or \"expression\"."),
        )),
    }
}

/// Evaluates a `Conditions` object (`{ "match": "all" | "any", "conditions": [...] }`).
///
/// # Errors
///
/// Returns a non-retryable [`NodeError`] on malformed condition objects, unknown operators,
/// or incompatible value types.
pub(crate) fn evaluate_conditions(value: &Value, item_index: usize) -> Result<bool, NodeError> {
    let obj = value.as_object().ok_or_else(|| {
        NodeError::new(
            "invalid_params",
            format!(
                "Item {item_index}: conditions must be an object, got {}.",
                value_type_name(value)
            ),
        )
    })?;

    let match_mode = obj.get("match").and_then(Value::as_str).unwrap_or("all");
    let require_all = match match_mode {
        "all" => true,
        "any" => false,
        other => {
            return Err(NodeError::new(
                "invalid_params",
                format!("Item {item_index}: match mode must be \"all\" or \"any\", got {other:?}."),
            ));
        }
    };

    let entries = match obj.get("conditions") {
        Some(Value::Array(list)) => list.as_slice(),
        Some(other) => {
            return Err(NodeError::new(
                "invalid_params",
                format!(
                    "Item {item_index}: conditions list must be an array, got {}.",
                    value_type_name(other)
                ),
            ));
        }
        None => &[],
    };

    if entries.is_empty() {
        return Ok(require_all);
    }

    for (idx, entry) in entries.iter().enumerate() {
        let cond = entry.as_object().ok_or_else(|| {
            NodeError::new(
                "invalid_params",
                format!(
                    "Item {item_index}, condition {idx}: expected an object, got {}.",
                    value_type_name(entry)
                ),
            )
        })?;
        let operator = cond
            .get("operator")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                NodeError::new(
                    "invalid_params",
                    format!("Item {item_index}, condition {idx}: missing operator string."),
                )
            })?;
        let left = cond.get("left").unwrap_or(&Value::Null);
        let right = cond.get("right").unwrap_or(&Value::Null);
        let matched = evaluate_operator(operator, left, right).map_err(|mut err| {
            err.message = format!("Item {item_index}, condition {idx}: {}", err.message);
            err
        })?;

        if require_all && !matched {
            return Ok(false);
        }
        if !require_all && matched {
            return Ok(true);
        }
    }

    Ok(require_all)
}

/// Evaluates a single condition operator without silently converting types.
///
/// # Errors
///
/// Returns a non-retryable [`NodeError`] if the operator is unknown or the operand types
/// do not match what the operator requires.
pub(crate) fn evaluate_operator(
    operator: &str,
    left: &Value,
    right: &Value,
) -> Result<bool, NodeError> {
    match operator {
        "exists" => Ok(!left.is_null()),
        "not_exists" => Ok(left.is_null()),
        "is_empty" => Ok(is_empty_value(left)),
        "is_not_empty" => Ok(!is_empty_value(left)),
        "equals" => values_equal_strict(left, right),
        "not_equals" => Ok(!values_equal_strict(left, right)?),
        "contains" => eval_contains(left, right),
        "not_contains" => Ok(!eval_contains(left, right)?),
        "starts_with" => {
            let (l, r) = expect_strings("starts_with", left, right)?;
            Ok(l.starts_with(r))
        }
        "ends_with" => {
            let (l, r) = expect_strings("ends_with", left, right)?;
            Ok(l.ends_with(r))
        }
        "matches" => {
            let (_l, _r) = expect_strings("matches", left, right)?;
            Err(NodeError::new(
                "operator_unavailable",
                "The \"matches\" operator requires the regex crate to be added to ironpipe-nodes.",
            ))
        }
        "greater" => eval_number_cmp("greater", left, right, |a, b| a > b),
        "greater_or_equal" => eval_number_cmp("greater_or_equal", left, right, |a, b| a >= b),
        "less" => eval_number_cmp("less", left, right, |a, b| a < b),
        "less_or_equal" => eval_number_cmp("less_or_equal", left, right, |a, b| a <= b),
        "before" => eval_date_cmp("before", left, right, |a, b| a < b),
        "after" => eval_date_cmp("after", left, right, |a, b| a > b),
        "is_true" => expect_bool("is_true", left),
        "is_false" => Ok(!expect_bool("is_false", left)?),
        other => Err(NodeError::new(
            "unknown_operator",
            format!("Unknown condition operator {other:?}. Choose a supported operator."),
        )),
    }
}

/// Returns the human-readable JSON type name for error messages.
#[must_use]
pub(crate) fn value_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn is_empty_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::Bool(_) | Value::Number(_) => false,
    }
}

/// Strict equality that compares numbers numerically (`1 == 1.0`) but rejects
/// comparing different non-null types (such as `1` vs `"1"`).
pub(crate) fn values_equal_strict(left: &Value, right: &Value) -> Result<bool, NodeError> {
    match (left, right) {
        (Value::Null, Value::Null) => Ok(true),
        (Value::Null, _) | (_, Value::Null) => Ok(false),
        (Value::Bool(a), Value::Bool(b)) => Ok(a == b),
        (Value::Number(a), Value::Number(b)) => Ok(numbers_equal(a, b)),
        (Value::String(a), Value::String(b)) => Ok(a == b),
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return Ok(false);
            }
            for (x, y) in a.iter().zip(b.iter()) {
                if !values_equal_no_error(x, y) {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Value::Object(a), Value::Object(b)) => {
            if a.len() != b.len() {
                return Ok(false);
            }
            for (k, v) in a {
                match b.get(k) {
                    Some(other) if values_equal_no_error(v, other) => {}
                    _ => return Ok(false),
                }
            }
            Ok(true)
        }
        _ => Err(NodeError::new(
            "type_mismatch",
            format!(
                "Cannot compare {} with {}. Convert both sides to the same type \
                 (for example with String(...) or Number(...)).",
                value_type_name(left),
                value_type_name(right)
            ),
        )),
    }
}

fn values_equal_no_error(left: &Value, right: &Value) -> bool {
    values_equal_strict(left, right).unwrap_or(false)
}

fn numbers_equal(a: &serde_json::Number, b: &serde_json::Number) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(fa), Some(fb)) => fa == fb,
        _ => a == b,
    }
}

fn expect_strings<'a>(
    op: &str,
    left: &'a Value,
    right: &'a Value,
) -> Result<(&'a str, &'a str), NodeError> {
    match (left.as_str(), right.as_str()) {
        (Some(l), Some(r)) => Ok((l, r)),
        _ => Err(NodeError::new(
            "type_mismatch",
            format!(
                "Operator \"{op}\" expects string and string, got {} and {}. \
                 Convert values with String(...) in an expression.",
                value_type_name(left),
                value_type_name(right)
            ),
        )),
    }
}

fn eval_contains(left: &Value, right: &Value) -> Result<bool, NodeError> {
    match (left, right) {
        (Value::String(haystack), Value::String(needle)) => Ok(haystack.contains(needle.as_str())),
        (Value::Array(list), item) => Ok(list.iter().any(|el| values_equal_no_error(el, item))),
        _ => Err(NodeError::new(
            "type_mismatch",
            format!(
                "Operator \"contains\" expects string/string or array/value, got {} and {}. \
                 Convert text values with String(...) or pass a list on the left.",
                value_type_name(left),
                value_type_name(right)
            ),
        )),
    }
}

fn eval_number_cmp(
    op: &str,
    left: &Value,
    right: &Value,
    cmp: impl FnOnce(f64, f64) -> bool,
) -> Result<bool, NodeError> {
    match (left.as_f64(), right.as_f64()) {
        (Some(a), Some(b)) if a.is_finite() && b.is_finite() => Ok(cmp(a, b)),
        _ => Err(NodeError::new(
            "type_mismatch",
            format!(
                "Operator \"{op}\" expects number and number, got {} and {}. \
                 Convert numeric strings with Number(...) in an expression.",
                value_type_name(left),
                value_type_name(right)
            ),
        )),
    }
}

fn eval_date_cmp(
    op: &str,
    left: &Value,
    right: &Value,
    cmp: impl FnOnce(DateTime<Utc>, DateTime<Utc>) -> bool,
) -> Result<bool, NodeError> {
    let (Some(ls), Some(rs)) = (left.as_str(), right.as_str()) else {
        return Err(NodeError::new(
            "type_mismatch",
            format!(
                "Operator \"{op}\" expects ISO 8601 date strings, got {} and {}. \
                 Use a string such as \"2026-01-15\" or \"2026-01-15T10:30:00Z\".",
                value_type_name(left),
                value_type_name(right)
            ),
        ));
    };
    let ld = parse_iso_date(op, "left", ls)?;
    let rd = parse_iso_date(op, "right", rs)?;
    Ok(cmp(ld, rd))
}

fn parse_iso_date(op: &str, side: &str, text: &str) -> Result<DateTime<Utc>, NodeError> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(text) {
        return Ok(dt.with_timezone(&Utc));
    }
    if let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d")
        && let Some(dt) = date.and_hms_opt(0, 0, 0)
    {
        return Ok(dt.and_utc());
    }
    Err(NodeError::new(
        "invalid_date",
        format!(
            "Operator \"{op}\": {side} value {text:?} is not a valid ISO 8601 date. \
             Use \"YYYY-MM-DD\" or RFC 3339 with a timezone offset (such as \"2026-01-15T10:30:00Z\")."
        ),
    ))
}

fn expect_bool(op: &str, value: &Value) -> Result<bool, NodeError> {
    value.as_bool().ok_or_else(|| {
        NodeError::new(
            "type_mismatch",
            format!(
                "Operator \"{op}\" expects boolean, got {}. \
                 Use Boolean(...) or compare explicitly with equals.",
                value_type_name(value)
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn exists_and_empty_operators() {
        assert!(evaluate_operator("exists", &json!("a"), &json!(null)).unwrap());
        assert!(!evaluate_operator("exists", &json!(null), &json!(null)).unwrap());
        assert!(evaluate_operator("not_exists", &json!(null), &json!(null)).unwrap());
        assert!(evaluate_operator("is_empty", &json!(""), &json!(null)).unwrap());
        assert!(evaluate_operator("is_empty", &json!([]), &json!(null)).unwrap());
        assert!(evaluate_operator("is_empty", &json!({}), &json!(null)).unwrap());
        assert!(evaluate_operator("is_empty", &json!(null), &json!(null)).unwrap());
        assert!(!evaluate_operator("is_empty", &json!(0), &json!(null)).unwrap());
        assert!(!evaluate_operator("is_empty", &json!(false), &json!(null)).unwrap());
        assert!(evaluate_operator("is_not_empty", &json!("x"), &json!(null)).unwrap());
    }

    #[test]
    fn equals_compares_strictly_without_coercion() {
        assert!(evaluate_operator("equals", &json!(1), &json!(1.0)).unwrap());
        assert!(evaluate_operator("equals", &json!(null), &json!(null)).unwrap());
        assert!(!evaluate_operator("equals", &json!(null), &json!(false)).unwrap());
        let err = evaluate_operator("equals", &json!(1), &json!("1")).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
        assert!(err.message.contains("String(...)"));
        assert!(evaluate_operator("not_equals", &json!("a"), &json!("b")).unwrap());
        let err = evaluate_operator("not_equals", &json!(true), &json!(1)).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
    }

    #[test]
    fn text_and_list_operators() {
        assert!(evaluate_operator("contains", &json!("hello world"), &json!("world")).unwrap());
        assert!(evaluate_operator("not_contains", &json!("hello"), &json!("xyz")).unwrap());
        assert!(evaluate_operator("contains", &json!([1, 2, 3]), &json!(2.0)).unwrap());
        assert!(!evaluate_operator("contains", &json!([1, 2, 3]), &json!("2")).unwrap());
        assert!(evaluate_operator("starts_with", &json!("ironpipe"), &json!("iron")).unwrap());
        assert!(evaluate_operator("ends_with", &json!("ironpipe"), &json!("pipe")).unwrap());
        let err = evaluate_operator("starts_with", &json!(123), &json!("1")).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
        let err = evaluate_operator("matches", &json!("abc"), &json!("a.*")).unwrap_err();
        assert_eq!(err.code, "operator_unavailable");
    }

    #[test]
    fn number_operators_reject_strings() {
        assert!(evaluate_operator("greater", &json!(5), &json!(3)).unwrap());
        assert!(evaluate_operator("greater_or_equal", &json!(5), &json!(5.0)).unwrap());
        assert!(evaluate_operator("less", &json!(-1), &json!(0)).unwrap());
        assert!(evaluate_operator("less_or_equal", &json!(2), &json!(2)).unwrap());
        let err = evaluate_operator("greater", &json!("5"), &json!(3)).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
        assert!(err.message.contains("Number(...)"));
    }

    #[test]
    fn date_operators_respect_timezones() {
        // 2026-01-01T10:00:00+02:00 is 08:00:00Z, which is before 09:00:00Z
        assert!(
            evaluate_operator(
                "before",
                &json!("2026-01-01T10:00:00+02:00"),
                &json!("2026-01-01T09:00:00Z")
            )
            .unwrap()
        );
        // 2026-01-01T08:00:00-05:00 is 13:00:00Z, which is after 12:00:00Z
        assert!(
            evaluate_operator(
                "after",
                &json!("2026-01-01T08:00:00-05:00"),
                &json!("2026-01-01T12:00:00Z")
            )
            .unwrap()
        );
        assert!(evaluate_operator("before", &json!("2026-01-01"), &json!("2026-01-02")).unwrap());
        let err =
            evaluate_operator("before", &json!("not-a-date"), &json!("2026-01-02")).unwrap_err();
        assert_eq!(err.code, "invalid_date");
    }

    #[test]
    fn boolean_operators_reject_non_bools() {
        assert!(evaluate_operator("is_true", &json!(true), &json!(null)).unwrap());
        assert!(evaluate_operator("is_false", &json!(false), &json!(null)).unwrap());
        let err = evaluate_operator("is_true", &json!(1), &json!(null)).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
    }

    #[test]
    fn dot_path_blocks_prototype_pollution() {
        assert_eq!(parse_dot_path("user.name").unwrap(), vec!["user", "name"]);
        for bad in [
            "",
            "a..b",
            ".a",
            "a.",
            "__proto__",
            "a.constructor.b",
            "prototype",
        ] {
            assert!(parse_dot_path(bad).is_err(), "expected error for {bad:?}");
        }
    }
}
