//! Result, report, and exit-code shapes shared by the offline commands.
//!
//! # Exit codes
//!
//! | Code | Meaning |
//! | --- | --- |
//! | 0 | Success. |
//! | 1 | The run failed, timed out, or the workflow needs a wait or the server. |
//! | 2 | Wrong usage: bad flags, bad `--input`, or an unknown or ambiguous `--trigger`. |
//! | 3 | Invalid workflow file: missing, unreadable, malformed, or failed validation. |
//! | 4 | Other local error, such as a credentials file, database, or output failure. |
//! | 130 | Cancelled with Ctrl+C. |
//!
//! # JSON shapes
//!
//! `--json` prints one JSON document on stdout; logs and (outside `--json`) progress go
//! to stderr. Every shape has a top-level `"format": 1`.
//!
//! `ironpipe run --json`:
//!
//! ```json
//! {
//!   "format": 1,
//!   "ok": true,
//!   "status": "success",
//!   "exit_code": 0,
//!   "run": {
//!     "id": "019...",
//!     "status": "success",
//!     "duration_ms": 12,
//!     "output": [{ "greeting": "Hello, Ada!" }],
//!     "steps": [
//!       {
//!         "node_id": "start",
//!         "name": "Manual trigger",
//!         "type": "trigger.manual",
//!         "status": "success",
//!         "attempts": 1,
//!         "duration_ms": 1,
//!         "item_counts": { "main": 1 },
//!         "error": null
//!       }
//!     ],
//!     "error": null
//!   },
//!   "error": null
//! }
//! ```
//!
//! `status` is one of `success`, `failed`, `cancelled`, `invalid`, or `error`. `run` is
//! `null` when no run started. `error` is `null` unless the command itself failed before
//! or instead of a run; a failed run reports through `run.error` and `run.status`, and a
//! cancelled run through `run.status`. Error objects always have `"code"`, `"message"`,
//! `"node_id"`, and `"issues"` (an array of `{ "path", "node_id", "message" }`).
//!
//! `ironpipe validate --json`:
//!
//! ```json
//! {
//!   "format": 1,
//!   "ok": true,
//!   "file": "examples/hello.json",
//!   "name": "Hello",
//!   "errors": [],
//!   "warnings": []
//! }
//! ```
//!
//! `ironpipe nodes --json`:
//!
//! ```json
//! {
//!   "format": 1,
//!   "nodes": [
//!     {
//!       "type": "trigger.manual",
//!       "version": 1,
//!       "name": "Manual trigger",
//!       "description": "Starts a workflow when you run it by hand.",
//!       "group": "trigger",
//!       "icon": "play",
//!       "inputs": [],
//!       "params": [],
//!       "safe_to_repeat": true
//!     }
//!   ]
//! }
//! ```

use std::collections::BTreeMap;

use ironpipe_core::{Issue, NodeDescriptor, RunError, RunStatus, StepStatus};
use serde::Serialize;

/// Version of every JSON document printed by this binary.
pub(crate) const JSON_FORMAT: u32 = 1;
/// Successful command.
pub(crate) const EXIT_SUCCESS: u8 = 0;
/// The run failed, timed out, or needs a wait or the server.
pub(crate) const EXIT_RUN_FAILED: u8 = 1;
/// Wrong usage, including bad arguments and `--input` or `--trigger` values.
pub(crate) const EXIT_USAGE: u8 = 2;
/// The workflow file is missing, unreadable, malformed, or fails validation.
pub(crate) const EXIT_INVALID_WORKFLOW: u8 = 3;
/// Another local error, such as credentials, database, or output.
pub(crate) const EXIT_LOCAL_ERROR: u8 = 4;
/// Cancelled with Ctrl+C.
pub(crate) const EXIT_CANCELLED: u8 = 130;

/// Exit codes, JSON shapes, and credentials, shown after the global help.
pub(crate) const HELP_AFTER: &str = "\
Exit codes:
  0    success
  1    failed run, timeout, or a workflow that needs a wait or the server
  2    wrong usage
  3    invalid workflow file (missing, unreadable, malformed, or invalid)
  4    other local error (credentials file, database, output)
  130  cancelled with Ctrl+C

Offline credentials (never pass secrets as arguments):
  A JSON file, with --credentials <FILE> or IRONPIPE_CREDENTIALS_FILE:
    {
      \"api\": { \"type\": \"bearer\", \"fields\": { \"token\": \"...\" } }
    }
  Or environment variables for a credential reference <NAME>:
    IRONPIPE_CREDENTIAL_<NAME>_TYPE=<credential type>
    IRONPIPE_CREDENTIAL_<NAME>_<FIELD>=<value>
  <NAME> is upper-case; non-alphanumeric characters become underscores. FIELD is the
  field name, such as TOKEN, USERNAME, PASSWORD, NAME, VALUE, BASE_URL, or API_KEY.

--json prints one JSON document on stdout; see `ironpipe run --help`.";

/// `ironpipe run --help` details for inputs, credentials, and JSON.
pub(crate) const RUN_HELP_AFTER: &str = "\
Input:
  --input takes a JSON object, an array of objects, or @FILE to read JSON from a file.
  Without --input, the trigger receives one empty object item.

Offline runs:
  Without --data-dir, runs use an in-memory database and leave no files behind. With
  --data-dir, the SQLite database is <DIR>/ironpipe.db.
  Runs start at a manual trigger. A workflow that only has webhook, schedule, form,
  chat, Telegram, workflow-call, or error triggers needs `ironpipe serve`. Steps that
  wait, respond to an HTTP request, or run another workflow also need the server.

Credentials:
  A JSON file, with --credentials <FILE> or IRONPIPE_CREDENTIALS_FILE:
    {
      \"api\": { \"type\": \"bearer\", \"fields\": { \"token\": \"...\" } }
    }
  Or environment variables for a credential reference <NAME>:
    IRONPIPE_CREDENTIAL_<NAME>_TYPE=<credential type>
    IRONPIPE_CREDENTIAL_<NAME>_<FIELD>=<value>
  <NAME> is upper-case; non-alphanumeric characters become underscores. FIELD is the
  field name, such as TOKEN, USERNAME, PASSWORD, NAME, VALUE, BASE_URL, or API_KEY.
  Secrets are never accepted as command arguments and never printed.

Output:
  Results go to stdout as one JSON object per output item. Progress, step logs, and
  errors go to stderr. With --json, stdout gets one document:
  {\"format\":1,\"ok\":bool,\"status\":\"success|failed|cancelled|invalid|error\",
   \"exit_code\":0..130,\"run\":{...}|null,\"error\":{...}|null}
  where a run has id, status, duration_ms, output, steps, and error, and each step has
  node_id, name, type, status, attempts, duration_ms, item_counts, and error.";

/// One command-level problem in the stable JSON error shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ErrorReport {
    /// Stable machine-readable code, such as `invalid_workflow` or `needs_server`.
    pub code: String,
    /// What happened and what to do next. Never contains secret values.
    pub message: String,
    /// The step concerned, if any.
    pub node_id: Option<String>,
    /// Validation problems, if any.
    pub issues: Vec<Issue>,
}

impl ErrorReport {
    /// An error without issues or a step.
    pub(crate) fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            node_id: None,
            issues: Vec::new(),
        }
    }

    /// Adds validation issues.
    pub(crate) fn with_issues(mut self, issues: Vec<Issue>) -> Self {
        self.issues = issues;
        self
    }

    /// Converts a completed run's failure.
    pub(crate) fn from_run_error(error: &RunError) -> Self {
        Self {
            code: error.error.code.clone(),
            message: error.error.message.clone(),
            node_id: error.node_id.clone(),
            issues: Vec::new(),
        }
    }
}

/// Why a run command failed before a run could finish.
#[derive(Debug, Clone)]
pub(crate) struct CommandFailure {
    /// Process exit code.
    pub exit_code: u8,
    /// Top-level status in JSON.
    pub status: RunStatusLabel,
    /// The structured error.
    pub error: ErrorReport,
    /// Partial run report, when a run had started.
    pub run: Option<RunReport>,
}

/// The top-level `status` of `ironpipe run --json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RunStatusLabel {
    /// The run ended well.
    Success,
    /// The run ended with an error or the workflow cannot run offline.
    Failed,
    /// The run stopped because of Ctrl+C.
    Cancelled,
    /// The workflow file or the selected trigger is invalid.
    Invalid,
    /// Another command-level error.
    Error,
}

impl CommandFailure {
    /// A usage problem: exit 2.
    pub(crate) fn usage(message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_USAGE,
            status: RunStatusLabel::Error,
            error: ErrorReport::new("usage", message),
            run: None,
        }
    }

    /// An invalid workflow: exit 3.
    pub(crate) fn invalid(message: impl Into<String>, issues: Vec<Issue>) -> Self {
        Self {
            exit_code: EXIT_INVALID_WORKFLOW,
            status: RunStatusLabel::Invalid,
            error: ErrorReport::new("invalid_workflow", message).with_issues(issues),
            run: None,
        }
    }

    /// Another local error: exit 4.
    pub(crate) fn local(code: &str, message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_LOCAL_ERROR,
            status: RunStatusLabel::Error,
            error: ErrorReport::new(code, message),
            run: None,
        }
    }

    /// A valid workflow that cannot run without the server: exit 1.
    pub(crate) fn unavailable(code: &str, message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_RUN_FAILED,
            status: RunStatusLabel::Failed,
            error: ErrorReport::new(code, message),
            run: None,
        }
    }
}

/// `ironpipe run --json` document.
#[derive(Debug, Serialize)]
pub(crate) struct RunOutput {
    /// Format version, always [`JSON_FORMAT`].
    pub format: u32,
    /// Whether the command succeeded.
    pub ok: bool,
    /// Top-level outcome.
    pub status: RunStatusLabel,
    /// Process exit code.
    pub exit_code: u8,
    /// The run, if one started.
    pub run: Option<RunReport>,
    /// The command-level error, if the command failed without a run result.
    pub error: Option<ErrorReport>,
}

impl RunOutput {
    /// Builds a run document.
    pub(crate) fn new(
        status: RunStatusLabel,
        exit_code: u8,
        run: Option<RunReport>,
        error: Option<ErrorReport>,
    ) -> Self {
        Self {
            format: JSON_FORMAT,
            ok: exit_code == EXIT_SUCCESS,
            status,
            exit_code,
            run,
            error,
        }
    }
}

/// A started run.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct RunReport {
    /// Run ID.
    pub id: String,
    /// Terminal status of the run.
    pub status: RunStatus,
    /// Wall-clock time from start to result.
    pub duration_ms: u64,
    /// Items emitted by the last finished step, as JSON objects.
    pub output: Vec<serde_json::Value>,
    /// Steps that took part, in run sequence order.
    pub steps: Vec<StepReport>,
    /// Failure of the run, if any.
    pub error: Option<ErrorReport>,
}

impl RunReport {
    /// Builds a report from a finished run result.
    pub(crate) fn from_result(
        id: &str,
        result: &ironpipe_core::RunResult,
        steps: Vec<StepReport>,
        duration_ms: u64,
    ) -> Self {
        Self {
            id: id.to_owned(),
            status: result.status,
            duration_ms,
            output: result
                .output
                .iter()
                .map(|item| serde_json::Value::Object(item.json.clone()))
                .collect(),
            steps,
            error: result.error.as_ref().map(ErrorReport::from_run_error),
        }
    }
}

/// One step in a run report.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct StepReport {
    /// Step ID.
    pub node_id: String,
    /// Display name from the workflow.
    pub name: String,
    /// Step type, such as `logic.set`.
    #[serde(rename = "type")]
    pub node_type: String,
    /// Final or current status.
    pub status: StepStatus,
    /// Attempts started; 0 for a skipped step.
    pub attempts: u32,
    /// Active time, or `null` for a skipped step.
    pub duration_ms: Option<u64>,
    /// Items emitted on each output port.
    pub item_counts: BTreeMap<String, usize>,
    /// Failure of the step, if any.
    pub error: Option<ErrorReport>,
}

/// `ironpipe validate --json` document.
#[derive(Debug, Serialize)]
pub(crate) struct ValidateOutput {
    /// Format version, always [`JSON_FORMAT`].
    pub format: u32,
    /// Whether there are no errors.
    pub ok: bool,
    /// Path shown on the command line.
    pub file: String,
    /// Workflow name, if the file parsed.
    pub name: Option<String>,
    /// Validation errors, or the parse/read problem.
    pub errors: Vec<Issue>,
    /// Warnings that block nothing.
    pub warnings: Vec<Issue>,
}

/// `ironpipe nodes --json` document.
#[derive(Debug, Serialize)]
pub(crate) struct NodesOutput {
    /// Format version, always [`JSON_FORMAT`].
    pub format: u32,
    /// Every registered step descriptor, ordered by type and version.
    pub nodes: Vec<NodeDescriptor>,
}

/// Writes one line to stderr, ignoring a closed or unwritable stderr.
pub(crate) fn stderr_line(line: impl AsRef<str>) {
    use std::io::Write;
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{}", line.as_ref());
}

/// Writes text to stdout, turning a broken pipe or other write failure into `Err`.
pub(crate) fn write_stdout(text: &str) -> Result<(), std::io::Error> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

/// Serializes a JSON document with a trailing newline.
pub(crate) fn json_document<T: Serialize>(value: &T) -> Result<String, String> {
    let mut text = serde_json::to_string_pretty(value)
        .map_err(|error| format!("Could not format the JSON output: {error}"))?;
    text.push('\n');
    Ok(text)
}
