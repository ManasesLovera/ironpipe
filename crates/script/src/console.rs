//! Bounded `console.log` capture shared across a single evaluation.

use std::sync::{Arc, Mutex};

use ironpipe_core::{LogEntry, LogLevel};
use rquickjs::{
    Ctx, Function, Object, Result as JsResult, Value, function::Rest, object::Property,
};

use crate::convert::{js_value_to_log_string, remaining_budget_or_default};

/// Maximum number of log entries captured per evaluation.
const MAX_LOG_LINES: usize = 10_000;

/// Truncation notice emitted once when the byte or line limit is reached.
const TRUNCATED_MESSAGE: &str = "[console output truncated]";

/// Shared log buffer so lines written before a timeout, memory error, or
/// exception are still available on [`ironpipe_core::ScriptError::logs`].
#[derive(Debug, Clone)]
pub(crate) struct LogBuffer {
    inner: Arc<Mutex<LogBufferInner>>,
}

#[derive(Debug)]
struct LogBufferInner {
    entries: Vec<LogEntry>,
    used_bytes: usize,
    max_bytes: usize,
    truncated: bool,
}

impl LogBuffer {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(LogBufferInner {
                entries: Vec::new(),
                used_bytes: 0,
                max_bytes,
                truncated: false,
            })),
        }
    }

    pub(crate) fn remaining_bytes(&self) -> usize {
        match self.inner.lock() {
            Ok(guard) => {
                if guard.truncated {
                    0
                } else {
                    guard
                        .max_bytes
                        .saturating_sub(guard.used_bytes)
                        .saturating_sub(TRUNCATED_MESSAGE.len())
                }
            }
            Err(_) => 0,
        }
    }

    pub(crate) fn push(&self, level: LogLevel, message: String) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        if guard.truncated {
            return;
        }
        let usable = guard.max_bytes.saturating_sub(TRUNCATED_MESSAGE.len());
        if guard.entries.len() >= MAX_LOG_LINES
            || guard.used_bytes.saturating_add(message.len()) > usable
        {
            guard.truncated = true;
            if guard.used_bytes.saturating_add(TRUNCATED_MESSAGE.len()) <= guard.max_bytes {
                guard.used_bytes += TRUNCATED_MESSAGE.len();
                guard.entries.push(LogEntry {
                    level: LogLevel::Warn,
                    message: TRUNCATED_MESSAGE.to_owned(),
                });
            }
            return;
        }
        guard.used_bytes = guard.used_bytes.saturating_add(message.len());
        guard.entries.push(LogEntry { level, message });
    }

    pub(crate) fn is_truncated(&self) -> bool {
        self.inner.lock().map(|g| g.truncated).unwrap_or(true)
    }

    pub(crate) fn mark_truncated(&self) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        if guard.truncated {
            return;
        }
        guard.truncated = true;
        let remaining = guard.max_bytes.saturating_sub(guard.used_bytes);
        if remaining >= TRUNCATED_MESSAGE.len() {
            guard.used_bytes += TRUNCATED_MESSAGE.len();
            guard.entries.push(LogEntry {
                level: LogLevel::Warn,
                message: TRUNCATED_MESSAGE.to_owned(),
            });
        }
    }

    pub(crate) fn take(&self) -> Vec<LogEntry> {
        self.inner
            .lock()
            .map(|mut guard| std::mem::take(&mut guard.entries))
            .unwrap_or_default()
    }
}

/// Installs a minimal `console` global with `log`, `info`, `warn`, `error`, and `debug`.
pub(crate) fn install_console<'js>(ctx: &Ctx<'js>, buffer: &LogBuffer) -> JsResult<()> {
    let console = Object::new(ctx.clone())?;
    for (name, level) in [
        ("log", LogLevel::Info),
        ("info", LogLevel::Info),
        ("debug", LogLevel::Debug),
        ("warn", LogLevel::Warn),
        ("error", LogLevel::Error),
    ] {
        let buf = buffer.clone();
        let func = Function::new(
            ctx.clone(),
            move |call_ctx: Ctx<'js>, args: Rest<Value<'js>>| {
                if buf.is_truncated() {
                    return;
                }
                let mut remaining = remaining_budget_or_default(buf.remaining_bytes());
                let mut line = String::new();
                for (i, arg) in args.0.iter().enumerate() {
                    if i > 0 {
                        if remaining == 0 {
                            buf.mark_truncated();
                            return;
                        }
                        line.push(' ');
                        remaining -= 1;
                    }
                    match js_value_to_log_string(&call_ctx, arg, &mut remaining) {
                        Ok(part) => line.push_str(&part),
                        Err(_) => {
                            buf.mark_truncated();
                            return;
                        }
                    }
                }
                buf.push(level, line);
            },
        )?;
        console.prop(name, Property::from(func).writable().configurable())?;
    }
    ctx.globals()
        .prop("console", Property::from(console).writable().configurable())?;
    Ok(())
}
