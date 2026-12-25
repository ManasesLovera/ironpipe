//! The condition evaluator shared by If, Filter, and Switch.

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use ironpipe_core::{NodeError, ParamIssue};
use serde_json::Value;

/// All supported condition operators from `plan/ARCHITECTURE.md`.
pub(crate) const OPERATORS: &[&str] = &[
    // Any type
    "equals",
    "not_equals",
    "exists",
    "not_exists",
    "is_empty",
    "is_not_empty",
    // Text (first two also work on lists)
    "contains",
    "not_contains",
    "starts_with",
    "ends_with",
    "matches",
    // Numbers
    "greater",
    "greater_or_equal",
    "less",
    "less_or_equal",
    // Dates
    "before",
    "after",
    // Booleans
    "is_true",
    "is_false",
];

/// Reserved object keys that dot paths must never traverse or write.
const FORBIDDEN_SEGMENTS: &[&str] = &["__proto__", "prototype", "constructor"];

/// Splits and validates a dot path, rejecting empty or prototype-polluting segments.
pub(crate) fn parse_dot_path(path: &str) -> Result<Vec<&str>, NodeError> {
    if path.trim().is_empty() {
        return Err(NodeError::new(
            "invalid_path",
            "Enter a field path such as user.email.",
        ));
    }
    let segments: Vec<&str> = path.split('.').collect();
    for segment in &segments {
        if segment.is_empty() {
            return Err(NodeError::new(
                "invalid_path",
                format!("The field path {path:?} has an empty segment. Remove extra dots."),
            ));
        }
        if FORBIDDEN_SEGMENTS.contains(segment) {
            return Err(NodeError::new(
                "invalid_path",
                format!(
                    "The field path {path:?} uses the reserved key {segment:?}. \
                     Choose a different field name."
                ),
            ));
        }
    }
    Ok(segments)
}

/// Validates a dot path for use in [`ironpipe_core::Node::validate`].
pub(crate) fn validate_dot_path(path: &str, issue_path: &str) -> Option<ParamIssue> {
    parse_dot_path(path)
        .err()
        .map(|err| ParamIssue::new(issue_path, err.message))
}

/// Looks up a value at a validated dot path inside a JSON object.
pub(crate) fn get_by_path<'a>(
    root: &'a serde_json::Map<String, Value>,
    segments: &[&str],
) -> Option<&'a Value> {
    let (first, rest) = segments.split_first()?;
    let mut current = root.get(*first)?;
    for segment in rest {
        match current {
            Value::Object(map) => current = map.get(*segment)?,
            Value::Array(list) => {
                let idx = segment.parse::<usize>().ok()?;
                current = list.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(current)
}

/// Validates a stored `Conditions` parameter object without panicking on bad shapes.
pub(crate) fn validate_conditions(value: &Value, base_path: &str) -> Vec<ParamIssue> {
    let mut issues = Vec::new();
    let Some(obj) = value.as_object() else {
        issues.push(ParamIssue::new(
            base_path,
            "Conditions must be an object with \"match\" and \"conditions\".",
        ));
        return issues;
    };

    if let Some(m) = obj.get("match") {
        match m.as_str() {
            Some("all" | "any") => {}
            _ => issues.push(ParamIssue::new(
                format!("{base_path}.match"),
                "Use \"all\" or \"any\" for match.",
            )),
        }
    }

    let Some(list) = obj.get("conditions").and_then(Value::as_array) else {
        issues.push(ParamIssue::new(
            format!("{base_path}.conditions"),
            "Conditions must contain a list of rules.",
        ));
        return issues;
    };

    for (i, entry) in list.iter().enumerate() {
        let entry_path = format!("{base_path}.conditions[{i}]");
        let Some(cond) = entry.as_object() else {
            issues.push(ParamIssue::new(
                entry_path,
                "Each condition must be an object.",
            ));
            continue;
        };
        let op = cond.get("operator").and_then(Value::as_str);
        match op {
            Some(name) if OPERATORS.contains(&name) => {
                if name == "matches"
                    && let Some(pattern) = cond.get("right").and_then(Value::as_str)
                    && !pattern.contains("{{")
                    && let Err(msg) = compile_regex(pattern)
                {
                    issues.push(ParamIssue::new(
                        format!("{entry_path}.right"),
                        format!("Invalid regular expression: {msg}."),
                    ));
                }
            }
            Some(other) => issues.push(ParamIssue::new(
                format!("{entry_path}.operator"),
                format!(
                    "Unknown operator {other:?}. Choose one of: {}.",
                    OPERATORS.join(", ")
                ),
            )),
            None => issues.push(ParamIssue::new(
                format!("{entry_path}.operator"),
                "Choose an operator for this condition.",
            )),
        }
    }

    issues
}

/// Evaluates a resolved `Conditions` object: `{ "match": "all"|"any", "conditions": [...] }`.
pub(crate) fn evaluate_conditions(value: &Value) -> Result<bool, NodeError> {
    let obj = value.as_object().ok_or_else(|| {
        NodeError::new(
            "invalid_conditions",
            "Conditions must be an object with \"match\" and \"conditions\".",
        )
    })?;

    let match_all = match obj.get("match").and_then(Value::as_str) {
        None | Some("all") => true,
        Some("any") => false,
        Some(other) => {
            return Err(NodeError::new(
                "invalid_conditions",
                format!("Invalid match value {other:?}. Use \"all\" or \"any\"."),
            ));
        }
    };

    let list = obj
        .get("conditions")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            NodeError::new(
                "invalid_conditions",
                "Conditions must contain a \"conditions\" list.",
            )
        })?;

    if match_all {
        for entry in list {
            if !evaluate_one(entry)? {
                return Ok(false);
            }
        }
        Ok(true)
    } else {
        for entry in list {
            if evaluate_one(entry)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Evaluates a single resolved condition object.
pub(crate) fn evaluate_one(value: &Value) -> Result<bool, NodeError> {
    let obj = value
        .as_object()
        .ok_or_else(|| NodeError::new("invalid_conditions", "Each condition must be an object."))?;

    let operator = obj.get("operator").and_then(Value::as_str).ok_or_else(|| {
        NodeError::new(
            "invalid_conditions",
            "Each condition needs an \"operator\".",
        )
    })?;

    let left = obj.get("left").unwrap_or(&Value::Null);
    let right = obj.get("right").unwrap_or(&Value::Null);

    match operator {
        "exists" => Ok(!left.is_null()),
        "not_exists" => Ok(left.is_null()),
        "is_empty" => Ok(is_empty(left)),
        "is_not_empty" => Ok(!is_empty(left)),
        "equals" => values_equal(left, right, "equals"),
        "not_equals" => values_equal(left, right, "not_equals").map(|eq| !eq),
        "contains" => eval_contains(left, right, "contains"),
        "not_contains" => eval_contains(left, right, "not_contains").map(|c| !c),
        "starts_with" => {
            let (a, b) = expect_strings(left, right, "starts_with")?;
            Ok(a.starts_with(b))
        }
        "ends_with" => {
            let (a, b) = expect_strings(left, right, "ends_with")?;
            Ok(a.ends_with(b))
        }
        "matches" => {
            let (text, pattern) = expect_strings(left, right, "matches")?;
            let regex = compile_regex(pattern).map_err(|msg| {
                NodeError::new(
                    "invalid_pattern",
                    format!("The \"matches\" pattern {pattern:?} is invalid: {msg}."),
                )
            })?;
            Ok(regex.is_match(text))
        }
        "greater" => compare_numbers(left, right, "greater").map(|o| o.is_gt()),
        "greater_or_equal" => compare_numbers(left, right, "greater_or_equal").map(|o| o.is_ge()),
        "less" => compare_numbers(left, right, "less").map(|o| o.is_lt()),
        "less_or_equal" => compare_numbers(left, right, "less_or_equal").map(|o| o.is_le()),
        "before" => compare_dates(left, right, "before").map(|o| o.is_lt()),
        "after" => compare_dates(left, right, "after").map(|o| o.is_gt()),
        "is_true" => expect_bool(left, "is_true"),
        "is_false" => expect_bool(left, "is_false").map(|b| !b),
        other => Err(NodeError::new(
            "invalid_operator",
            format!(
                "Unknown operator {other:?}. Choose one of: {}.",
                OPERATORS.join(", ")
            ),
        )),
    }
}

/// Evaluates a condition or boolean expression for Filter and If.
pub(crate) fn evaluate_step_params(params: &Value) -> Result<bool, NodeError> {
    let mode = params
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("conditions");
    match mode {
        "expression" => {
            let expr = params.get("expression").unwrap_or(&Value::Null);
            expr.as_bool().ok_or_else(|| {
                NodeError::new(
                    "type_mismatch",
                    format!(
                        "The expression must return true or false, not {}. \
                         Compare it explicitly, such as {{{{ $json.count > 0 }}}}.",
                        describe_value(expr)
                    ),
                )
            })
        }
        "conditions" => {
            let conditions = params.get("conditions").unwrap_or(&Value::Null);
            evaluate_conditions(conditions)
        }
        other => Err(NodeError::new(
            "invalid_mode",
            format!("Unknown mode {other:?}. Use \"conditions\" or \"expression\"."),
        )),
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
        Value::Bool(_) | Value::Number(_) => false,
    }
}

fn describe_value(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => format!("a boolean ({b})"),
        Value::Number(n) => format!("a number ({n})"),
        Value::String(s) => {
            let preview: String = s.chars().take(40).collect();
            if s.chars().count() > 40 {
                format!("a string ({preview:?}...)")
            } else {
                format!("a string ({preview:?})")
            }
        }
        Value::Array(_) => "a list".to_owned(),
        Value::Object(_) => "an object".to_owned(),
    }
}

fn values_equal(left: &Value, right: &Value, operator: &str) -> Result<bool, NodeError> {
    match (left, right) {
        (Value::Null, Value::Null) => Ok(true),
        (Value::Null, _) | (_, Value::Null) => Ok(false),
        (Value::Bool(a), Value::Bool(b)) => Ok(a == b),
        (Value::Number(a), Value::Number(b)) => {
            Ok(numbers_cmp(a, b).is_some_and(std::cmp::Ordering::is_eq))
        }
        (Value::String(a), Value::String(b)) => Ok(a == b),
        (Value::Array(a), Value::Array(b)) => Ok(strict_eq(a, b)),
        (Value::Object(a), Value::Object(b)) => Ok(a.len() == b.len()
            && a.iter()
                .all(|(k, v)| b.get(k).is_some_and(|rv| strict_value_eq(v, rv)))),
        _ => Err(NodeError::new(
            "type_mismatch",
            format!(
                "Cannot compare {} with {} using \"{operator}\". \
                 Use matching types, or convert one side in an expression.",
                describe_value(left),
                describe_value(right)
            ),
        )),
    }
}

fn strict_eq(a: &[Value], b: &[Value]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| strict_value_eq(x, y))
}

fn strict_value_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => {
            numbers_cmp(x, y).is_some_and(std::cmp::Ordering::is_eq)
        }
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => strict_eq(x, y),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|rv| strict_value_eq(v, rv)))
        }
        _ => false,
    }
}

fn eval_contains(left: &Value, right: &Value, operator: &str) -> Result<bool, NodeError> {
    match (left, right) {
        (Value::String(a), Value::String(b)) => Ok(a.contains(b.as_str())),
        (Value::Array(list), item) => Ok(list.iter().any(|el| strict_value_eq(el, item))),
        _ => Err(NodeError::new(
            "type_mismatch",
            format!(
                "The \"{operator}\" operator needs two strings or a list, not {} and {}. \
                 Check the field type or convert it in an expression.",
                describe_value(left),
                describe_value(right)
            ),
        )),
    }
}

fn expect_strings<'a>(
    left: &'a Value,
    right: &'a Value,
    operator: &str,
) -> Result<(&'a str, &'a str), NodeError> {
    match (left, right) {
        (Value::String(a), Value::String(b)) => Ok((a.as_str(), b.as_str())),
        _ => Err(NodeError::new(
            "type_mismatch",
            format!(
                "The \"{operator}\" operator needs strings, not {} and {}. \
                 Pass text values, or convert them with String(...) in an expression.",
                describe_value(left),
                describe_value(right)
            ),
        )),
    }
}

fn expect_bool(value: &Value, operator: &str) -> Result<bool, NodeError> {
    value.as_bool().ok_or_else(|| {
        NodeError::new(
            "type_mismatch",
            format!(
                "The \"{operator}\" operator needs a boolean (true or false), not {}. \
                 Pass a boolean, or compare the value explicitly in an expression.",
                describe_value(value)
            ),
        )
    })
}

fn compare_numbers(
    left: &Value,
    right: &Value,
    operator: &str,
) -> Result<std::cmp::Ordering, NodeError> {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => numbers_cmp(a, b).ok_or_else(|| {
            NodeError::new(
                "type_mismatch",
                format!(
                    "Cannot compare {a} and {b} with \"{operator}\" because one is not a finite number."
                ),
            )
        }),
        _ => Err(NodeError::new(
            "type_mismatch",
            format!(
                "The \"{operator}\" operator needs numbers, not {} and {}. \
                 Pass numbers, or convert them with Number(...) in an expression.",
                describe_value(left),
                describe_value(right)
            ),
        )),
    }
}

fn numbers_cmp(a: &serde_json::Number, b: &serde_json::Number) -> Option<std::cmp::Ordering> {
    if let (Some(x), Some(y)) = (a.as_i64(), b.as_i64()) {
        return Some(x.cmp(&y));
    }
    if let (Some(x), Some(y)) = (a.as_u64(), b.as_u64()) {
        return Some(x.cmp(&y));
    }
    if let (Some(x), Some(y)) = (a.as_f64(), b.as_f64()) {
        return x.partial_cmp(&y);
    }
    None
}

fn compare_dates(
    left: &Value,
    right: &Value,
    operator: &str,
) -> Result<std::cmp::Ordering, NodeError> {
    let a = parse_date(left, operator)?;
    let b = parse_date(right, operator)?;
    Ok(a.cmp(&b))
}

fn parse_date(value: &Value, operator: &str) -> Result<DateTime<Utc>, NodeError> {
    let text = value.as_str().ok_or_else(|| {
        NodeError::new(
            "type_mismatch",
            format!(
                "The \"{operator}\" operator needs date strings in ISO 8601 format, not {}. \
                 Use a string such as \"2026-01-15T09:00:00Z\" or \"2026-01-15\".",
                describe_value(value)
            ),
        )
    })?;
    let trimmed = text.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.with_timezone(&Utc));
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S%.f") {
        return Ok(ndt.and_utc());
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f") {
        return Ok(ndt.and_utc());
    }
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        && let Some(ndt) = d.and_hms_opt(0, 0, 0)
    {
        return Ok(ndt.and_utc());
    }
    Err(NodeError::new(
        "invalid_date",
        format!(
            "Could not parse {trimmed:?} as a date for \"{operator}\". \
             Use ISO 8601 format such as \"2026-01-15T09:00:00Z\" or \"2026-01-15\"."
        ),
    ))
}

// ---------------------------------------------------------------------------
// Minimal linear-time (Thompson NFA) regex matcher for the `matches` operator.
// Avoids catastrophic backtracking (ReDoS) without adding a dependency.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum CharMatcher {
    Any,
    Literal(char),
    Class {
        negated: bool,
        items: Vec<ClassItem>,
    },
}

#[derive(Debug, Clone)]
enum ClassItem {
    Single(char),
    Range(char, char),
    Digit,
    Word,
    Space,
    NotDigit,
    NotWord,
    NotSpace,
}

impl CharMatcher {
    fn matches(&self, ch: char) -> bool {
        match self {
            Self::Any => ch != '\n',
            Self::Literal(c) => *c == ch,
            Self::Class { negated, items } => {
                let hit = items.iter().any(|item| match item {
                    ClassItem::Single(c) => *c == ch,
                    ClassItem::Range(lo, hi) => (*lo..=*hi).contains(&ch),
                    ClassItem::Digit => ch.is_ascii_digit(),
                    ClassItem::Word => ch.is_ascii_alphanumeric() || ch == '_',
                    ClassItem::Space => ch.is_whitespace(),
                    ClassItem::NotDigit => !ch.is_ascii_digit(),
                    ClassItem::NotWord => !(ch.is_ascii_alphanumeric() || ch == '_'),
                    ClassItem::NotSpace => !ch.is_whitespace(),
                });
                if *negated { !hit } else { hit }
            }
        }
    }
}

#[derive(Debug, Clone)]
enum State {
    Match,
    StartAnchor { next: usize },
    EndAnchor { next: usize },
    Char { matcher: CharMatcher, next: usize },
    Split { a: usize, b: usize },
}

#[derive(Debug, Clone)]
struct CompiledRegex {
    states: Vec<State>,
    start: usize,
}

const MAX_REGEX_STATES: usize = 4096;

struct RegexParser {
    chars: Vec<char>,
    pos: usize,
    states: Vec<State>,
}

fn compile_regex(pattern: &str) -> Result<CompiledRegex, String> {
    let mut parser = RegexParser {
        chars: pattern.chars().collect(),
        pos: 0,
        states: Vec::new(),
    };
    let (start, ends) = parser.parse_alt()?;
    if let Some(ch) = parser.peek() {
        return Err(format!("unexpected character {ch:?}"));
    }
    let accept = parser.push(State::Match)?;
    parser.patch(&ends, accept);
    Ok(CompiledRegex {
        states: parser.states,
        start,
    })
}

impl RegexParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn push(&mut self, state: State) -> Result<usize, String> {
        if self.states.len() >= MAX_REGEX_STATES {
            return Err("pattern is too complex".to_owned());
        }
        let id = self.states.len();
        self.states.push(state);
        Ok(id)
    }

    fn patch(&mut self, targets: &[usize], dest: usize) {
        for &id in targets {
            match &mut self.states[id] {
                State::StartAnchor { next }
                | State::EndAnchor { next }
                | State::Char { next, .. } => *next = dest,
                State::Split { b, .. } => *b = dest,
                State::Match => {}
            }
        }
    }

    fn parse_alt(&mut self) -> Result<(usize, Vec<usize>), String> {
        let (mut start, mut ends) = self.parse_seq()?;
        while self.peek() == Some('|') {
            self.next();
            let (s2, e2) = self.parse_seq()?;
            start = self.push(State::Split { a: start, b: s2 })?;
            ends.extend(e2);
        }
        Ok((start, ends))
    }

    fn parse_seq(&mut self) -> Result<(usize, Vec<usize>), String> {
        let mut start: Option<usize> = None;
        let mut ends: Vec<usize> = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' || ch == ')' {
                break;
            }
            let (s, e) = self.parse_quantified()?;
            if let Some(prev_start) = start {
                self.patch(&ends, s);
                start = Some(prev_start);
            } else {
                start = Some(s);
            }
            ends = e;
        }
        if let Some(s) = start {
            Ok((s, ends))
        } else {
            // Empty branch matches immediately via a split placeholder patched by caller.
            let id = self.push(State::StartAnchor { next: usize::MAX })?;
            // Represent epsilon with a Char-less transition: use Split patched on both? Better:
            // reuse StartAnchor? No, StartAnchor checks index == 0. Use a literal-free Split!
            self.states[id] = State::Split { a: id, b: id };
            Ok((id, vec![id]))
        }
    }

    fn parse_quantified(&mut self) -> Result<(usize, Vec<usize>), String> {
        let atom_start_pos = self.pos;
        let (s, e) = self.parse_atom()?;
        match self.peek() {
            Some('*') => {
                self.next();
                let split = self.push(State::Split {
                    a: s,
                    b: usize::MAX,
                })?;
                self.patch(&e, split);
                Ok((split, vec![split]))
            }
            Some('+') => {
                self.next();
                let split = self.push(State::Split {
                    a: s,
                    b: usize::MAX,
                })?;
                self.patch(&e, split);
                Ok((s, vec![split]))
            }
            Some('?') => {
                self.next();
                let split = self.push(State::Split {
                    a: s,
                    b: usize::MAX,
                })?;
                let mut outs = e;
                outs.push(split);
                Ok((split, outs))
            }
            Some('{') => {
                let save = self.pos;
                if let Some((min, max)) = self.try_parse_brace_quantifier() {
                    let slice_end = save;
                    self.build_bounded_repeat(atom_start_pos, slice_end, (s, e), min, max)
                } else {
                    self.pos = save;
                    Ok((s, e))
                }
            }
            _ => Ok((s, e)),
        }
    }

    fn try_parse_brace_quantifier(&mut self) -> Option<(usize, Option<usize>)> {
        if self.next() != Some('{') {
            return None;
        }
        let min = self.parse_uint()?;
        let max = match self.next()? {
            '}' => Some(min),
            ',' => {
                if self.peek() == Some('}') {
                    self.next();
                    None
                } else {
                    let m = self.parse_uint()?;
                    if self.next() != Some('}') {
                        return None;
                    }
                    Some(m)
                }
            }
            _ => return None,
        };
        if let Some(m) = max
            && m < min
        {
            return None;
        }
        Some((min, max))
    }

    fn parse_uint(&mut self) -> Option<usize> {
        let mut val: usize = 0;
        let mut saw = false;
        while let Some(ch) = self.peek() {
            if let Some(d) = ch.to_digit(10) {
                saw = true;
                val = val.checked_mul(10)?.checked_add(d as usize)?;
                self.next();
            } else {
                break;
            }
        }
        saw.then_some(val)
    }

    fn reparse_atom(
        &mut self,
        atom_start_pos: usize,
        atom_end_pos: usize,
        restore_pos: usize,
    ) -> Result<(usize, Vec<usize>), String> {
        self.pos = atom_start_pos;
        let res = self.parse_atom();
        debug_assert_eq!(self.pos, atom_end_pos);
        self.pos = restore_pos;
        res
    }

    fn build_bounded_repeat(
        &mut self,
        atom_start_pos: usize,
        atom_end_pos: usize,
        first: (usize, Vec<usize>),
        min: usize,
        max: Option<usize>,
    ) -> Result<(usize, Vec<usize>), String> {
        if max.unwrap_or(min) > 100 || min > 100 {
            return Err("repetition count is too large (max 100)".to_owned());
        }
        let restore_pos = self.pos;

        let mut chain_start: Option<usize> = None;
        let mut chain_ends: Vec<usize> = Vec::new();
        let mut first_used = false;

        for _ in 0..min {
            let (s, e) = if !first_used {
                first_used = true;
                first.clone()
            } else {
                self.reparse_atom(atom_start_pos, atom_end_pos, restore_pos)?
            };
            if chain_start.is_none() {
                chain_start = Some(s);
            } else {
                self.patch(&chain_ends, s);
            }
            chain_ends = e;
        }

        match max {
            Some(m) => {
                for _ in min..m {
                    let (s, e) = if !first_used {
                        first_used = true;
                        first.clone()
                    } else {
                        self.reparse_atom(atom_start_pos, atom_end_pos, restore_pos)?
                    };
                    let split = self.push(State::Split {
                        a: s,
                        b: usize::MAX,
                    })?;
                    if chain_start.is_none() {
                        chain_start = Some(split);
                    } else {
                        self.patch(&chain_ends, split);
                    }
                    chain_ends = e;
                    chain_ends.push(split);
                }
            }
            None => {
                let (s, e) = if !first_used {
                    first
                } else {
                    self.reparse_atom(atom_start_pos, atom_end_pos, restore_pos)?
                };
                let split = self.push(State::Split {
                    a: s,
                    b: usize::MAX,
                })?;
                self.patch(&e, split);
                if chain_start.is_none() {
                    chain_start = Some(split);
                } else {
                    self.patch(&chain_ends, split);
                }
                chain_ends = vec![split];
            }
        }

        if let Some(s) = chain_start {
            Ok((s, chain_ends))
        } else {
            let id = self.push(State::Split {
                a: usize::MAX,
                b: usize::MAX,
            })?;
            self.states[id] = State::Split { a: id, b: id };
            Ok((id, vec![id]))
        }
    }

    fn parse_atom(&mut self) -> Result<(usize, Vec<usize>), String> {
        let ch = self
            .next()
            .ok_or_else(|| "unexpected end of pattern".to_owned())?;
        match ch {
            '^' => {
                let id = self.push(State::StartAnchor { next: usize::MAX })?;
                Ok((id, vec![id]))
            }
            '$' => {
                let id = self.push(State::EndAnchor { next: usize::MAX })?;
                Ok((id, vec![id]))
            }
            '.' => {
                let id = self.push(State::Char {
                    matcher: CharMatcher::Any,
                    next: usize::MAX,
                })?;
                Ok((id, vec![id]))
            }
            '(' => {
                let (s, e) = self.parse_alt()?;
                if self.next() != Some(')') {
                    return Err("missing closing ')'".to_owned());
                }
                Ok((s, e))
            }
            '[' => {
                let matcher = self.parse_class()?;
                let id = self.push(State::Char {
                    matcher,
                    next: usize::MAX,
                })?;
                Ok((id, vec![id]))
            }
            '\\' => {
                let escaped = self.next().ok_or_else(|| "trailing backslash".to_owned())?;
                let matcher = match escaped {
                    'd' => CharMatcher::Class {
                        negated: false,
                        items: vec![ClassItem::Digit],
                    },
                    'D' => CharMatcher::Class {
                        negated: false,
                        items: vec![ClassItem::NotDigit],
                    },
                    'w' => CharMatcher::Class {
                        negated: false,
                        items: vec![ClassItem::Word],
                    },
                    'W' => CharMatcher::Class {
                        negated: false,
                        items: vec![ClassItem::NotWord],
                    },
                    's' => CharMatcher::Class {
                        negated: false,
                        items: vec![ClassItem::Space],
                    },
                    'S' => CharMatcher::Class {
                        negated: false,
                        items: vec![ClassItem::NotSpace],
                    },
                    'n' => CharMatcher::Literal('\n'),
                    'r' => CharMatcher::Literal('\r'),
                    't' => CharMatcher::Literal('\t'),
                    other => CharMatcher::Literal(other),
                };
                let id = self.push(State::Char {
                    matcher,
                    next: usize::MAX,
                })?;
                Ok((id, vec![id]))
            }
            '*' | '+' | '?' => Err(format!("nothing before quantifier {ch:?}")),
            other => {
                let id = self.push(State::Char {
                    matcher: CharMatcher::Literal(other),
                    next: usize::MAX,
                })?;
                Ok((id, vec![id]))
            }
        }
    }

    fn parse_class(&mut self) -> Result<CharMatcher, String> {
        let negated = if self.peek() == Some('^') {
            self.next();
            true
        } else {
            false
        };
        let mut items = Vec::new();
        let mut first = true;
        while let Some(ch) = self.next() {
            if ch == ']' && !first {
                return Ok(CharMatcher::Class { negated, items });
            }
            first = false;
            let start = if ch == '\\' {
                let esc = self
                    .next()
                    .ok_or_else(|| "trailing backslash in class".to_owned())?;
                match esc {
                    'd' => {
                        items.push(ClassItem::Digit);
                        continue;
                    }
                    'D' => {
                        items.push(ClassItem::NotDigit);
                        continue;
                    }
                    'w' => {
                        items.push(ClassItem::Word);
                        continue;
                    }
                    'W' => {
                        items.push(ClassItem::NotWord);
                        continue;
                    }
                    's' => {
                        items.push(ClassItem::Space);
                        continue;
                    }
                    'S' => {
                        items.push(ClassItem::NotSpace);
                        continue;
                    }
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    other => other,
                }
            } else {
                ch
            };
            if self.peek() == Some('-') {
                let save = self.pos;
                self.next();
                if let Some(end_ch) = self.peek()
                    && end_ch != ']'
                {
                    let end = if end_ch == '\\' {
                        self.next();
                        match self
                            .next()
                            .ok_or_else(|| "trailing backslash in range".to_owned())?
                        {
                            'n' => '\n',
                            'r' => '\r',
                            't' => '\t',
                            other => other,
                        }
                    } else {
                        self.next();
                        end_ch
                    };
                    if end < start {
                        return Err(format!("invalid character range {start}-{end}"));
                    }
                    items.push(ClassItem::Range(start, end));
                    continue;
                }
                self.pos = save;
            }
            items.push(ClassItem::Single(start));
        }
        Err("missing closing ']'".to_owned())
    }
}

impl CompiledRegex {
    fn is_match(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let len = chars.len();
        let mut current = Vec::new();
        let mut next = Vec::new();
        let mut visited = vec![0u32; self.states.len()];
        let mut stamp: u32 = 1;

        // Seed the start state at position 0. StartAnchor still restricts `^`.
        self.add_state(
            self.start,
            &chars,
            0,
            &mut current,
            &mut visited,
            stamp,
        );
        let mut pos = 0;

        loop {
            for &id in &current {
                if matches!(self.states[id], State::Match) {
                    return true;
                }
            }
            if pos >= len {
                return false;
            }
            let ch = chars[pos];
            pos += 1;
            stamp = stamp.wrapping_add(1);
            if stamp == 0 {
                visited.fill(0);
                stamp = 1;
            }
            next.clear();
            for &id in &current {
                if let State::Char { matcher, next: dst } = &self.states[id]
                    && matcher.matches(ch)
                {
                    self.add_state(*dst, &chars, pos, &mut next, &mut visited, stamp);
                }
            }
            // Unanchored search: also start a fresh match at every position.
            // A leading `^` is enforced by StartAnchor, which only allows pos == 0.
            self.add_state(self.start, &chars, pos, &mut next, &mut visited, stamp);
            if next.is_empty() {
                return false;
            }
            std::mem::swap(&mut current, &mut next);
        }
    }

    fn add_state(
        &self,
        id: usize,
        chars: &[char],
        pos: usize,
        list: &mut Vec<usize>,
        visited: &mut [u32],
        stamp: u32,
    ) {
        if id == usize::MAX || visited[id] == stamp {
            return;
        }
        visited[id] = stamp;
        match &self.states[id] {
            State::Split { a, b } => {
                if *a != id {
                    self.add_state(*a, chars, pos, list, visited, stamp);
                }
                if *b != id {
                    self.add_state(*b, chars, pos, list, visited, stamp);
                }
            }
            State::StartAnchor { next } => {
                if pos == 0 {
                    self.add_state(*next, chars, pos, list, visited, stamp);
                }
            }
            State::EndAnchor { next } => {
                if pos == chars.len() {
                    self.add_state(*next, chars, pos, list, visited, stamp);
                }
            }
            State::Char { .. } | State::Match => list.push(id),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn cond(left: Value, operator: &str, right: Value) -> Value {
        json!({ "left": left, "operator": operator, "right": right })
    }

    #[test]
    fn equals_and_not_equals_strict_types() {
        assert!(evaluate_one(&cond(json!(42), "equals", json!(42))).unwrap());
        assert!(evaluate_one(&cond(json!(42), "equals", json!(42.0))).unwrap());
        assert!(!evaluate_one(&cond(json!(42), "equals", json!(43))).unwrap());
        assert!(evaluate_one(&cond(json!("a"), "equals", json!("a"))).unwrap());
        assert!(evaluate_one(&cond(json!(true), "equals", json!(true))).unwrap());
        assert!(evaluate_one(&cond(json!(null), "equals", json!(null))).unwrap());
        assert!(!evaluate_one(&cond(json!(null), "equals", json!("a"))).unwrap());
        assert!(evaluate_one(&cond(json!(null), "not_equals", json!("a"))).unwrap());
        assert!(evaluate_one(&cond(json!(1), "not_equals", json!(2))).unwrap());

        let err = evaluate_one(&cond(json!("42"), "equals", json!(42))).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
        assert!(err.message.contains("matching types"));

        let err = evaluate_one(&cond(json!(true), "equals", json!(1))).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
    }

    #[test]
    fn existence_and_emptiness() {
        assert!(evaluate_one(&cond(json!(""), "exists", json!(null))).unwrap());
        assert!(evaluate_one(&cond(json!(0), "exists", json!(null))).unwrap());
        assert!(evaluate_one(&cond(json!(false), "exists", json!(null))).unwrap());
        assert!(!evaluate_one(&cond(json!(null), "exists", json!(null))).unwrap());
        assert!(evaluate_one(&cond(json!(null), "not_exists", json!(null))).unwrap());

        assert!(evaluate_one(&cond(json!(null), "is_empty", json!(null))).unwrap());
        assert!(evaluate_one(&cond(json!("  "), "is_empty", json!(null))).unwrap());
        assert!(evaluate_one(&cond(json!([]), "is_empty", json!(null))).unwrap());
        assert!(evaluate_one(&cond(json!({}), "is_empty", json!(null))).unwrap());
        assert!(!evaluate_one(&cond(json!(0), "is_empty", json!(null))).unwrap());
        assert!(!evaluate_one(&cond(json!(false), "is_empty", json!(null))).unwrap());
        assert!(evaluate_one(&cond(json!([1]), "is_not_empty", json!(null))).unwrap());
    }

    #[test]
    fn text_and_list_operators() {
        assert!(evaluate_one(&cond(json!("hello world"), "contains", json!("world"))).unwrap());
        assert!(evaluate_one(&cond(json!("hello"), "not_contains", json!("xyz"))).unwrap());
        assert!(evaluate_one(&cond(json!("hello"), "starts_with", json!("he"))).unwrap());
        assert!(evaluate_one(&cond(json!("hello"), "ends_with", json!("lo"))).unwrap());
        assert!(evaluate_one(&cond(json!([1, "a", true]), "contains", json!("a"))).unwrap());
        assert!(!evaluate_one(&cond(json!([1, "a"]), "contains", json!("1"))).unwrap());
        assert!(evaluate_one(&cond(json!([1, 2]), "not_contains", json!(3))).unwrap());

        let err = evaluate_one(&cond(json!(123), "contains", json!("1"))).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
        let err = evaluate_one(&cond(json!(null), "starts_with", json!("a"))).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
    }

    #[test]
    fn regex_matches_and_invalid_pattern() {
        assert!(evaluate_one(&cond(json!("order-123"), "matches", json!(r"^order-\d+$"))).unwrap());
        assert!(
            !evaluate_one(&cond(json!("order-abc"), "matches", json!(r"^order-\d+$"))).unwrap()
        );
        assert!(evaluate_one(&cond(json!("cat"), "matches", json!(r"c(a|o)t"))).unwrap());
        assert!(evaluate_one(&cond(json!("aaa"), "matches", json!(r"^a{2,4}$"))).unwrap());
        assert!(!evaluate_one(&cond(json!("a"), "matches", json!(r"^a{2,4}$"))).unwrap());
        assert!(evaluate_one(&cond(json!("abc"), "matches", json!(r"[a-z]+"))).unwrap());
        assert!(evaluate_one(&cond(json!("123"), "matches", json!(r"[^a-z]+"))).unwrap());

        let err = evaluate_one(&cond(json!("abc"), "matches", json!(r"[unclosed"))).unwrap_err();
        assert_eq!(err.code, "invalid_pattern");

        // ReDoS-style pattern finishes instantly in Thompson NFA.
        let evil = "(a+)+$";
        let input = format!("{}b", "a".repeat(30));
        assert!(!evaluate_one(&cond(json!(input), "matches", json!(evil))).unwrap());

        // Unanchored matching stays linear on long non-matching input.
        let long = "a".repeat(100_000);
        let started = std::time::Instant::now();
        assert!(!evaluate_one(&cond(json!(long), "matches", json!(".*x"))).unwrap());
        assert!(!evaluate_one(&cond(json!("b".repeat(100_000)), "matches", json!("a+b"))).unwrap());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn number_and_boolean_operators() {
        assert!(evaluate_one(&cond(json!(10), "greater", json!(5))).unwrap());
        assert!(evaluate_one(&cond(json!(5), "greater_or_equal", json!(5))).unwrap());
        assert!(evaluate_one(&cond(json!(3), "less", json!(5))).unwrap());
        assert!(evaluate_one(&cond(json!(5), "less_or_equal", json!(5))).unwrap());
        assert!(evaluate_one(&cond(json!(true), "is_true", json!(null))).unwrap());
        assert!(evaluate_one(&cond(json!(false), "is_false", json!(null))).unwrap());

        let err = evaluate_one(&cond(json!("10"), "greater", json!(5))).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
        let err = evaluate_one(&cond(json!(1), "is_true", json!(null))).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
        let err = evaluate_one(&cond(json!("false"), "is_false", json!(null))).unwrap_err();
        assert_eq!(err.code, "type_mismatch");
    }

    #[test]
    fn dates_with_timezones() {
        // 10:00+02:00 is the exact same instant as 08:00Z.
        assert!(
            !evaluate_one(&cond(
                json!("2026-06-01T10:00:00+02:00"),
                "before",
                json!("2026-06-01T08:00:00Z")
            ))
            .unwrap()
        );
        assert!(
            !evaluate_one(&cond(
                json!("2026-06-01T10:00:00+02:00"),
                "after",
                json!("2026-06-01T08:00:00Z")
            ))
            .unwrap()
        );
        // 09:00+02:00 == 07:00Z < 08:00Z.
        assert!(
            evaluate_one(&cond(
                json!("2026-06-01T09:00:00+02:00"),
                "before",
                json!("2026-06-01T08:00:00Z")
            ))
            .unwrap()
        );
        // 09:00-04:00 == 13:00Z > 08:00Z.
        assert!(
            evaluate_one(&cond(
                json!("2026-06-01T09:00:00-04:00"),
                "after",
                json!("2026-06-01T08:00:00Z")
            ))
            .unwrap()
        );
        assert!(evaluate_one(&cond(json!("2026-01-01"), "before", json!("2026-01-02"))).unwrap());

        let err =
            evaluate_one(&cond(json!("not-a-date"), "before", json!("2026-01-01"))).unwrap_err();
        assert_eq!(err.code, "invalid_date");
    }

    #[test]
    fn match_all_and_any() {
        let all = json!({
            "match": "all",
            "conditions": [
                cond(json!(5), "greater", json!(1)),
                cond(json!("hi"), "equals", json!("hi"))
            ]
        });
        assert!(evaluate_conditions(&all).unwrap());

        let any = json!({
            "match": "any",
            "conditions": [
                cond(json!(0), "greater", json!(1)),
                cond(json!("hi"), "equals", json!("hi"))
            ]
        });
        assert!(evaluate_conditions(&any).unwrap());
    }

    #[test]
    fn dot_path_rejects_prototype_keys() {
        for bad in [
            "__proto__",
            "a.__proto__.b",
            "constructor",
            "a.prototype.x",
            "",
            "a..b",
        ] {
            assert!(
                parse_dot_path(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
        assert_eq!(
            parse_dot_path("user.address.city").unwrap(),
            vec!["user", "address", "city"]
        );
    }
}
