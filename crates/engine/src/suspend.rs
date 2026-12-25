//! Suspending and resuming steps.
//!
//! A step that returns [`ironpipe_core::NodeOutcome::Suspend`] is saved as `waiting`
//! together with a suspension row that holds only the hash of its 32-byte resume
//! token, its wake time, the child runs it waits for, and what a public page shows. The
//! run's task lets the other branches finish; when nothing else can run, the run's
//! status becomes `waiting` and the engine drops everything it held in memory for the
//! run. Only the stored rows remain, and a later resume, or recovery at the next start,
//! rebuilds the graph from the saved steps and the run's own definition.
//!
//! Requesting the resume URL before suspending creates the token of that step. The
//! token works once: claiming the suspension is a single atomic store operation, so
//! any number of concurrent resumes of one token continue the run exactly once.
//!
//! # Resuming a child run
//!
//! A suspension with [`ironpipe_core::SuspendKind::ChildRun`] lists the child runs it
//! waits for in `child_run_ids`. When the last of them ends, the parent is resumed
//! with [`ironpipe_core::ResumeData::ChildFinished`], whose value has this shape:
//!
//! ```json
//! {
//!   "children": [
//!     {
//!       "run_id": "0195f3a2-0000-7000-8000-000000000000",
//!       "status": "success",
//!       "output": [{ "value": 1 }],
//!       "error": null
//!     }
//!   ]
//! }
//! ```
//!
//! `children` follows the order of `child_run_ids`; `output` holds the JSON objects of
//! the child run's output items; `error` is `null` or `{ "code", "message", "node_id" }`.

use std::fmt::Write as _;

use chrono::{DateTime, Utc};
use ironpipe_core::{
    Item, PortMap, ResumeData, RunError, RunId, RunStatus, StepStatus, SuspendRequest,
    SuspensionId,
    store::{StepRecord, Suspension, TokenHash},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Random bytes of a resume token.
const TOKEN_BYTES: usize = 32;

/// The unhashed text of a resume token of one step.
#[derive(Debug, Clone)]
pub(crate) struct ResumeToken {
    /// The text put in the resume URL.
    pub(crate) text: String,
    /// The hash kept in the store.
    pub(crate) hash: TokenHash,
}

impl ResumeToken {
    /// Creates a token from 32 random bytes, written as 64 lowercase hex digits.
    pub(crate) fn generate() -> Self {
        let bytes: [u8; TOKEN_BYTES] = rand::random();
        let mut text = String::with_capacity(TOKEN_BYTES * 2);
        for byte in bytes {
            let _ = write!(text, "{byte:02x}");
        }
        let hash = hash_token(&text);
        Self { text, hash }
    }
}

/// Hashes the text of a resume token, the way `suspensions.token_hash` stores it.
pub(crate) fn hash_token(text: &str) -> TokenHash {
    TokenHash(Sha256::digest(text.as_bytes()).to_vec())
}

/// Why a waiting or interrupted step starts again.
#[derive(Debug, Clone)]
pub(crate) enum StartMode {
    /// A suspension was claimed; the step continues with `Node::resume`.
    Resume {
        /// What claimed it.
        data: ResumeData,
    },
    /// A crash interrupted a step that is safe to repeat; it runs again from its saved
    /// input.
    Rerun,
}

/// A step to start again although the graph does not choose it.
#[derive(Debug, Clone)]
pub(crate) struct PendingStart {
    /// The step.
    pub(crate) node_id: String,
    /// Its saved order in the run.
    pub(crate) seq: u64,
    /// Its saved input.
    pub(crate) input: PortMap,
    /// Attempts already made.
    pub(crate) attempts: u32,
    /// When the step first started.
    pub(crate) started_at: Option<DateTime<Utc>>,
    /// Why it starts again.
    pub(crate) mode: StartMode,
}

/// One child run as carried by [`ResumeData::ChildFinished`].
#[derive(Debug, Clone)]
pub(crate) struct ChildResult {
    /// The child run.
    pub(crate) run_id: RunId,
    /// How it ended.
    pub(crate) status: RunStatus,
    /// Its output items.
    pub(crate) output: Vec<Item>,
    /// Why it failed, if it did.
    pub(crate) error: Option<RunError>,
}

/// The JSON value given to the parent with [`ResumeData::ChildFinished`].
pub(crate) fn child_payload(results: &[ChildResult]) -> Value {
    let children: Vec<Value> = results
        .iter()
        .map(|result| {
            json!({
                "run_id": result.run_id.to_string(),
                "status": result.status.as_str(),
                "output": result
                    .output
                    .iter()
                    .map(|item| Value::Object(item.json.clone()))
                    .collect::<Vec<_>>(),
                "error": result.error.as_ref().map(|error| json!({
                    "code": error.error.code,
                    "message": error.error.message,
                    "node_id": error.node_id,
                })),
            })
        })
        .collect();
    json!({ "children": children })
}

/// Whether `suspension` is the newest wait of its step that was not cancelled. An
/// earlier wait was answered before, or was superseded when the step waited again, so
/// its claim must not be replayed.
pub(crate) fn is_latest_for_node(suspension: &Suspension, all: &[Suspension]) -> bool {
    !all.iter().any(|other| {
        other.node_id == suspension.node_id
            && other.cancelled_at.is_none()
            && (other.created_at, other.id) > (suspension.created_at, suspension.id)
    })
}

/// Builds the suspension row of a step that asks to wait.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_suspension(
    id: SuspensionId,
    run_id: RunId,
    node_id: &str,
    request: &SuspendRequest,
    token_hash: TokenHash,
    child_run_ids: Vec<RunId>,
    page: Value,
    now: DateTime<Utc>,
) -> Suspension {
    Suspension {
        id,
        run_id,
        node_id: node_id.to_owned(),
        kind: request.kind,
        token_hash: Some(token_hash),
        wake_at: request.wake_at,
        page,
        child_run_ids,
        created_at: now,
        claimed_at: None,
        resume_data: None,
        cancelled_at: None,
    }
}

/// The output items of a stored run: those of its last step that produced output, by
/// sequence number.
pub(crate) fn last_output(steps: &[StepRecord]) -> Vec<Item> {
    steps
        .iter()
        .filter(|step| {
            step.status == StepStatus::Success
                || (step.status == StepStatus::Failed && step.output.is_some())
        })
        .filter_map(|step| step.output.as_ref().map(|output| (step.seq, output)))
        .max_by_key(|(seq, _)| *seq)
        .map(|(_, output)| output.values().flatten().cloned().collect())
        .unwrap_or_default()
}

/// A step record with the same data but another status and end time.
pub(crate) fn with_outcome(
    record: &StepRecord,
    status: StepStatus,
    error: Option<ironpipe_core::NodeError>,
    ended_at: Option<DateTime<Utc>>,
) -> StepRecord {
    StepRecord {
        node_id: record.node_id.clone(),
        seq: record.seq,
        status,
        attempts: record.attempts,
        input: record.input.clone(),
        output: record.output.clone(),
        error,
        logs: record.logs.clone(),
        started_at: record.started_at,
        ended_at,
    }
}
