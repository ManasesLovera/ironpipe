//! Fixed limits from the execution rules.

use std::time::Duration;

/// Limits for one evaluation by a script engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptLimits {
    /// Longest running time.
    pub time: Duration,
    /// Largest memory use in bytes.
    pub memory_bytes: usize,
    /// Largest result in bytes of JSON.
    pub output_bytes: usize,
}

/// Limits for `{{ }}` expressions.
pub const EXPRESSION: ScriptLimits = ScriptLimits {
    time: Duration::from_millis(250),
    memory_bytes: 16 * 1024 * 1024,
    output_bytes: 1024 * 1024,
};

/// Limits for scripts.
pub const SCRIPT: ScriptLimits = ScriptLimits {
    time: Duration::from_secs(10),
    memory_bytes: 64 * 1024 * 1024,
    output_bytes: 10 * 1024 * 1024,
};

/// Most steps of one run that execute at once.
pub const MAX_PARALLEL_STEPS: usize = 4;

/// Most attempts a step's retry setting may ask for.
pub const MAX_ATTEMPTS: u32 = 10;

/// Deepest chain of child workflows.
pub const MAX_CHILD_DEPTH: u32 = 10;
