//! Mapping QuickJS errors and stop reasons to [`ScriptError`].

use std::sync::atomic::{AtomicU8, Ordering};

use ironpipe_core::{LogEntry, ScriptError, ScriptErrorKind};
use rquickjs::{CaughtError, Ctx, Error as JsError, Runtime};

/// Why the interrupt handler stopped execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum StopReason {
    /// Execution was not interrupted.
    None = 0,
    /// The evaluation exceeded its time limit.
    Timeout = 1,
    /// The caller's cancellation token fired.
    Cancelled = 2,
}

/// Shared atomic flag written by the QuickJS interrupt handler and job drainer.
#[derive(Debug, Default)]
pub(crate) struct StopFlag(AtomicU8);

impl StopFlag {
    pub(crate) fn new() -> Self {
        Self(AtomicU8::new(StopReason::None as u8))
    }

    pub(crate) fn set(&self, reason: StopReason) {
        let _ = self.0.compare_exchange(
            StopReason::None as u8,
            reason as u8,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }

    pub(crate) fn get(&self) -> StopReason {
        match self.0.load(Ordering::SeqCst) {
            1 => StopReason::Timeout,
            2 => StopReason::Cancelled,
            _ => StopReason::None,
        }
    }
}

/// Source position adjustment from wrapped evaluation code back to user source.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SourceOffset {
    /// 1-based line number where the user's source begins in the original text.
    pub(crate) base_line: u32,
    /// 1-based column number where the user's source begins on `base_line`.
    pub(crate) base_column: u32,
    /// Number of wrapper lines inserted before line 1 of the user's source.
    pub(crate) wrapper_lines: u32,
}

impl SourceOffset {
    /// Offset for a script wrapped with `(function(){\n...`.
    pub(crate) const SCRIPT: Self = Self {
        base_line: 1,
        base_column: 1,
        wrapper_lines: 1,
    };

    /// Offset for an expression wrapped with `(\n...\n)` inside a template.
    pub(crate) fn expression(base_line: u32, base_column: u32) -> Self {
        Self {
            base_line,
            base_column,
            wrapper_lines: 1,
        }
    }

    pub(crate) fn adjust(self, line: Option<u32>, col: Option<u32>) -> (Option<u32>, Option<u32>) {
        let Some(raw_line) = line else {
            return (None, None);
        };
        if raw_line <= self.wrapper_lines {
            return (Some(self.base_line), Some(self.base_column));
        }
        let user_line_offset = raw_line - self.wrapper_lines - 1;
        let mapped_line = self.base_line.saturating_add(user_line_offset);
        let mapped_col = col.map(|c| {
            if user_line_offset == 0 {
                self.base_column.saturating_add(c.saturating_sub(1))
            } else {
                c
            }
        });
        (Some(mapped_line), mapped_col)
    }
}

/// Converts a caught QuickJS error into a [`ScriptError`] with captured logs.
pub(crate) fn map_caught_error<'js>(
    ctx: &Ctx<'js>,
    err: CaughtError<'js>,
    stop: &StopFlag,
    offset: SourceOffset,
    filename: &str,
    logs: Vec<LogEntry>,
) -> ScriptError {
    match stop.get() {
        StopReason::Timeout => {
            return ScriptError {
                kind: ScriptErrorKind::Timeout,
                message: "Script exceeded the time limit".to_owned(),
                line: None,
                column: None,
                logs,
            };
        }
        StopReason::Cancelled => {
            return ScriptError {
                kind: ScriptErrorKind::Cancelled,
                message: "Script was cancelled".to_owned(),
                line: None,
                column: None,
                logs,
            };
        }
        StopReason::None => {}
    }

    match err {
        CaughtError::Exception(exc) => {
            let name = exc.as_object().get::<_, String>("name").unwrap_or_default();
            let raw_msg = exc
                .message()
                .unwrap_or_else(|| "JavaScript execution failed".to_owned());

            // QuickJS may report an uncatchable interruption via InternalError.
            if name == "InternalError" && raw_msg == "interrupted" {
                return ScriptError {
                    kind: ScriptErrorKind::Timeout,
                    message: "Script exceeded the time limit".to_owned(),
                    line: None,
                    column: None,
                    logs,
                };
            }

            let kind = if name == "SyntaxError" {
                ScriptErrorKind::Syntax
            } else if is_memory_or_stack_error(&name, &raw_msg) {
                ScriptErrorKind::Memory
            } else {
                ScriptErrorKind::Runtime
            };

            let (raw_line, raw_col) = extract_position(&exc, filename);
            let (line, column) = offset.adjust(raw_line, raw_col);

            let message = if name.is_empty() {
                raw_msg
            } else {
                format!("{name}: {raw_msg}")
            };

            ScriptError {
                kind,
                message,
                line,
                column,
                logs,
            }
        }
        CaughtError::Value(val) => {
            let msg = ctx
                .json_stringify(val.clone())
                .ok()
                .flatten()
                .and_then(|s| s.to_string().ok())
                .unwrap_or_else(|| format!("{:?}", val.type_of()));
            ScriptError {
                kind: ScriptErrorKind::Runtime,
                message: format!("Thrown value: {msg}"),
                line: None,
                column: None,
                logs,
            }
        }
        CaughtError::Error(js_err) => map_js_error(js_err, logs),
    }
}

/// Reclassifies a non-object thrown value (such as `null`, which QuickJS leaves
/// behind when it runs out of memory while constructing `InternalError`) as
/// [`ScriptErrorKind::Memory`] when the runtime is at its malloc limit.
///
/// Must be called **outside** `ctx.with(...)` because `rt.memory_usage()` locks
/// the runtime mutex.
pub(crate) fn reclassify_oom(
    mut err: ScriptError,
    rt: &Runtime,
    memory_limit: usize,
) -> ScriptError {
    if err.kind == ScriptErrorKind::Runtime
        && memory_limit > 0
        && matches!(
            err.message.as_str(),
            "Thrown value: null" | "Thrown value: Null" | "Thrown value: Undefined"
        )
    {
        let usage = rt.memory_usage();
        let limit_i64 = i64::try_from(memory_limit).unwrap_or(i64::MAX);
        // QuickJS may fail an allocation slightly below the exact limit without
        // adding the failed request to `malloc_size`, so allow a margin.
        let margin_i64 = i64::try_from((memory_limit / 20).max(64 * 1024)).unwrap_or(64 * 1024);
        if usage.malloc_size >= limit_i64.saturating_sub(margin_i64) {
            err.kind = ScriptErrorKind::Memory;
            err.message = format!("Memory limit of {memory_limit} bytes exceeded");
        }
    }
    err
}

pub(crate) fn map_js_error(err: JsError, logs: Vec<LogEntry>) -> ScriptError {
    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    let kind = if lower.contains("out of memory") || lower.contains("stack overflow") {
        ScriptErrorKind::Memory
    } else if lower.contains("interrupted") {
        ScriptErrorKind::Timeout
    } else {
        ScriptErrorKind::Runtime
    };
    ScriptError {
        kind,
        message: msg,
        line: None,
        column: None,
        logs,
    }
}

fn is_memory_or_stack_error(name: &str, msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("out of memory")
        || lower.contains("stack overflow")
        || (name == "InternalError" && lower.contains("memory"))
        || (name == "RangeError" && lower.contains("stack"))
}

fn extract_position(exc: &rquickjs::Exception<'_>, filename: &str) -> (Option<u32>, Option<u32>) {
    let obj = exc.as_object();
    let line = obj
        .get::<_, i32>("lineNumber")
        .ok()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);
    let col = obj
        .get::<_, i32>("columnNumber")
        .ok()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);
    if line.is_some() {
        return (line, col);
    }

    if let Some(stack) = exc.stack() {
        let needle = format!("{filename}:");
        for stack_line in stack.lines() {
            if let Some(rest) = stack_line.split(&needle).nth(1) {
                let trimmed = rest.trim_end_matches(')');
                let mut parts = trimmed.split(':');
                let parsed_line = parts.next().and_then(|s| s.parse::<u32>().ok());
                let parsed_col = parts.next().and_then(|s| s.parse::<u32>().ok());
                if parsed_line.is_some() {
                    return (parsed_line, parsed_col);
                }
            }
        }
    }

    (None, None)
}
