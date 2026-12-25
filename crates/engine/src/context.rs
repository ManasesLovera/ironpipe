//! The context given to a running step, and the redaction of everything it produces.
//!
//! # Redaction rule
//!
//! The engine learns a credential's values when a step reads the credential through
//! [`NodeContext::credential`]. From then on, in the same run, every saved or
//! announced piece of data has those values replaced by `[redacted]`: step inputs and
//! outputs, log lines, errors with their details, streamed text, trigger responses, and
//! the run result. Data that flows between steps in memory is not changed, so a step
//! can pass a token it got from another step to a later step.
//!
//! - A value is replaced wherever it occurs inside a longer string, in object keys, and
//!   in its JSON-escaped form. Longer values are replaced first.
//! - Values shorter than [`MIN_SECRET_CHARS`] characters, and blank values, are never
//!   redacted. Replacing a value such as `1`, `true` or `admin` would destroy unrelated
//!   data and hide nothing, because such a value cannot protect an account on its own.
//! - Streamed text is held back while its end could still turn into a secret, so a
//!   secret split across two chunks is not sent in pieces.
//! - A step input saved before a credential was read cannot be redacted for it, but it
//!   is redacted again each time the step is saved.
//! - Other encodings of a secret, such as the Base64 text of a Basic authorization
//!   header, are not recognized.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock, PoisonError, RwLock, Weak},
};

use chrono::Utc;
use chrono_tz::Tz;
use ironpipe_core::{
    ChildRun, Clock, Credential, CredentialResolver, Item, JsonMap, LogEntry, LogLevel, Node,
    NodeContext, NodeError, NodeRegistry, NodeSpec, PortMap, ResponseBody, RunEventKind, RunId,
    RunInfo, RunReporter, Scope, ScopeRun, ScopeWorkflow, ScriptEngine, ScriptError, StepData,
    TriggerResponse, Workflow, WorkflowId, async_trait, resolve_params,
    store::{ChatStore, Store},
};
use serde_json::Value;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::{
    events::RunChannel,
    launcher::Inner,
    suspend::{PendingStart, ResumeToken},
};

/// The text that replaces a secret.
const REDACTED: &str = "[redacted]";

/// Secrets with fewer characters are not redacted (see the module documentation).
pub(crate) const MIN_SECRET_CHARS: usize = 6;

/// Log lines kept per step; later lines are dropped.
const MAX_LOG_ENTRIES: usize = 1000;

/// Replaces known secret values in data.
#[derive(Debug, Default)]
pub(crate) struct Redactor {
    /// Every variant to replace, longest first.
    secrets: RwLock<Vec<String>>,
}

impl Redactor {
    /// Learns every field value of a credential.
    pub(crate) fn learn(&self, credential: &Credential) {
        for secret in credential.fields.values() {
            self.learn_value(secret.expose());
        }
    }

    /// Learns one secret value, unless it is too short to redact safely.
    pub(crate) fn learn_value(&self, value: &str) {
        let mut variants = vec![value.to_owned()];
        let trimmed = value.trim();
        if trimmed != value {
            variants.push(trimmed.to_owned());
        }
        if let Ok(quoted) = serde_json::to_string(value)
            && let Some(inner) = quoted
                .strip_prefix('"')
                .and_then(|text| text.strip_suffix('"'))
            && inner != value
        {
            variants.push(inner.to_owned());
        }
        variants.retain(|v| v.chars().count() >= MIN_SECRET_CHARS && !v.trim().is_empty());
        if variants.is_empty() {
            return;
        }
        let mut secrets = self.secrets.write().unwrap_or_else(PoisonError::into_inner);
        for variant in variants {
            if !secrets.contains(&variant) {
                secrets.push(variant);
            }
        }
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    }

    /// Text with every known secret replaced.
    pub(crate) fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let secrets = self.secrets.read().unwrap_or_else(PoisonError::into_inner);
        let mut out = Cow::Borrowed(text);
        for secret in secrets.iter() {
            if out.contains(secret.as_str()) {
                out = Cow::Owned(out.replace(secret.as_str(), REDACTED));
            }
        }
        out
    }

    /// A JSON value with every string and key redacted.
    pub(crate) fn value(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.text(text).into_owned()),
            Value::Array(list) => Value::Array(list.iter().map(|v| self.value(v)).collect()),
            Value::Object(map) => Value::Object(self.map(map)),
            other => other.clone(),
        }
    }

    /// A JSON object with every string and key redacted.
    pub(crate) fn map(&self, map: &JsonMap) -> JsonMap {
        map.iter()
            .map(|(key, value)| (self.text(key).into_owned(), self.value(value)))
            .collect()
    }

    /// Items with their data redacted.
    pub(crate) fn items(&self, items: &[Item]) -> Vec<Item> {
        items
            .iter()
            .map(|item| Item::new(self.map(&item.json)))
            .collect()
    }

    /// Items by port with their data redacted.
    pub(crate) fn ports(&self, ports: &PortMap) -> PortMap {
        ports
            .iter()
            .map(|(port, items)| (port.clone(), self.items(items)))
            .collect()
    }

    /// An error with its code, message, and details redacted.
    pub(crate) fn error(&self, error: &NodeError) -> NodeError {
        NodeError {
            code: self.text(&error.code).into_owned(),
            message: self.text(&error.message).into_owned(),
            retryable: error.retryable,
            retry_after: error.retry_after,
            details: error.details.as_ref().map(|d| self.value(d)),
        }
    }

    /// A log line with its message redacted.
    pub(crate) fn entry(&self, entry: &LogEntry) -> LogEntry {
        LogEntry {
            level: entry.level,
            message: self.text(&entry.message).into_owned(),
        }
    }

    /// A trigger response with its headers and body redacted.
    pub(crate) fn response(&self, response: &TriggerResponse) -> TriggerResponse {
        TriggerResponse {
            status: response.status,
            headers: response
                .headers
                .iter()
                .map(|(name, value)| (self.text(name).into_owned(), self.text(value).into_owned()))
                .collect(),
            body: match &response.body {
                ResponseBody::Empty => ResponseBody::Empty,
                ResponseBody::Json(value) => ResponseBody::Json(self.value(value)),
                ResponseBody::Text(text) => ResponseBody::Text(self.text(text).into_owned()),
                ResponseBody::Redirect(url) => ResponseBody::Redirect(self.text(url).into_owned()),
            },
        }
    }

    /// How many bytes at the end of `pending` could still grow into a secret: the
    /// longest suffix that is a proper prefix of a secret.
    pub(crate) fn held_back(&self, pending: &str) -> usize {
        let secrets = self.secrets.read().unwrap_or_else(PoisonError::into_inner);
        let mut held = 0;
        for secret in secrets.iter() {
            let longest = (secret.len() - 1).min(pending.len());
            for len in (held + 1..=longest).rev() {
                if secret.is_char_boundary(len) && pending.ends_with(&secret[..len]) {
                    held = len;
                    break;
                }
            }
        }
        held
    }
}

/// What the engine was given; the same for every run.
pub(crate) struct Services {
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) store: Arc<dyn Store>,
    pub(crate) script: Arc<dyn ScriptEngine>,
    pub(crate) registry: Arc<NodeRegistry>,
    pub(crate) credentials: Arc<dyn CredentialResolver>,
    pub(crate) http: reqwest::Client,
    /// The engine that owns these services, set once by [`crate::Engine::new`].
    pub(crate) engine: OnceLock<Weak<Inner>>,
}

impl Services {
    /// The engine, unless it was dropped.
    pub(crate) fn inner(&self) -> Option<Arc<Inner>> {
        self.engine.get().and_then(Weak::upgrade)
    }
}

/// What exists from the moment a run is accepted, also while it is queued.
pub(crate) struct RunFrame {
    pub(crate) services: Arc<Services>,
    pub(crate) run_id: RunId,
    pub(crate) workflow_id: WorkflowId,
    pub(crate) workflow: Arc<Workflow>,
    pub(crate) channel: Arc<RunChannel>,
    pub(crate) redactor: Redactor,
    /// Fired by a request to cancel the run.
    pub(crate) user_cancel: CancellationToken,
    /// Set once the run decides its final status; a cancel after that is refused.
    pub(crate) finalizing: Mutex<bool>,
    pub(crate) reporter: Mutex<Option<RunReporter>>,
    /// The calling run, for child runs.
    pub(crate) parent_run: Option<RunId>,
    /// Resumes waiting to be picked up by the run's task.
    pub(crate) inbox: Mutex<Inbox>,
    /// Wakes the run's task when a resume arrives.
    pub(crate) resume_notify: Notify,
}

/// Resumes handed to an active run.
#[derive(Debug, Default)]
pub(crate) struct Inbox {
    /// Whether the run's task still takes resumes. Closed when the run releases its
    /// memory while waiting, or when it starts to end.
    pub(crate) open: bool,
    /// Resumes not yet started.
    pub(crate) jobs: Vec<PendingStart>,
}

impl RunFrame {
    /// Builds a frame whose inbox is open.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        services: Arc<Services>,
        run_id: RunId,
        workflow_id: WorkflowId,
        workflow: Arc<Workflow>,
        channel: Arc<RunChannel>,
        reporter: Option<RunReporter>,
        parent_run: Option<RunId>,
    ) -> Self {
        Self {
            services,
            run_id,
            workflow_id,
            workflow,
            channel,
            redactor: Redactor::default(),
            user_cancel: CancellationToken::new(),
            finalizing: Mutex::new(false),
            reporter: Mutex::new(reporter),
            parent_run,
            inbox: Mutex::new(Inbox {
                open: true,
                jobs: Vec::new(),
            }),
            resume_notify: Notify::new(),
        }
    }

    /// Sends an event. Call it after the matching state is saved.
    pub(crate) fn emit(&self, kind: RunEventKind) {
        self.channel.emit(self.services.clock.now(), kind);
    }

    /// Hands a resume to this run if it still takes them. Call under the engine's
    /// control lock.
    pub(crate) fn push_resume(&self, job: PendingStart) -> bool {
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        if !inbox.open {
            return false;
        }
        inbox.jobs.push(job);
        drop(inbox);
        self.resume_notify.notify_one();
        true
    }

    /// Takes the resumes waiting in the inbox.
    pub(crate) fn take_jobs(&self) -> Vec<PendingStart> {
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        inbox.jobs.drain(..).collect()
    }

    /// Refuses further resumes (and drops waiting ones).
    pub(crate) fn close_inbox(&self) {
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        inbox.open = false;
        inbox.jobs.clear();
    }

    /// Whether the inbox still takes resumes.
    pub(crate) fn takes_resumes(&self) -> bool {
        self.inbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .open
    }

    /// The engine this run belongs to, unless it was dropped.
    pub(crate) fn inner_arc(&self) -> Option<Arc<Inner>> {
        self.services.inner()
    }

    /// Takes the reporter out of the frame.
    pub(crate) fn take_reporter(&self) -> Option<RunReporter> {
        self.reporter
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

/// What exists once the run executes.
pub(crate) struct RunShared {
    pub(crate) frame: Arc<RunFrame>,
    pub(crate) info: RunInfo,
    pub(crate) vars: Arc<JsonMap>,
    pub(crate) tz: Tz,
    /// Fired to stop every running step, by a cancel, a timeout, or a failed step.
    pub(crate) abort: CancellationToken,
}

/// The log, and the streamed text, of one step across its attempts.
pub(crate) struct StepIo {
    frame: Arc<RunFrame>,
    node_id: String,
    state: Mutex<IoState>,
}

#[derive(Default)]
struct IoState {
    logs: Vec<LogEntry>,
    full: bool,
    pending: String,
}

impl StepIo {
    pub(crate) fn new(frame: Arc<RunFrame>, node_id: &str) -> Self {
        Self {
            frame,
            node_id: node_id.to_owned(),
            state: Mutex::default(),
        }
    }

    /// Adds a redacted line and announces it.
    pub(crate) fn log(&self, level: LogLevel, message: &str) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.full {
            return;
        }
        let entry = if state.logs.len() >= MAX_LOG_ENTRIES {
            state.full = true;
            LogEntry {
                level: LogLevel::Warn,
                message: format!(
                    "The log reached {MAX_LOG_ENTRIES} lines. Later lines are dropped."
                ),
            }
        } else {
            self.frame.redactor.entry(&LogEntry {
                level,
                message: message.to_owned(),
            })
        };
        state.logs.push(entry.clone());
        self.frame.emit(RunEventKind::StepLog {
            node_id: self.node_id.clone(),
            entry,
        });
    }

    /// Sends streamed text, holding back an ending that may become a secret.
    pub(crate) fn text(&self, chunk: &str) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.pending.push_str(chunk);
        let held = self.frame.redactor.held_back(&state.pending);
        let ready = state.pending.len() - held;
        if ready > 0 {
            let text = self
                .frame
                .redactor
                .text(&state.pending[..ready])
                .into_owned();
            state.pending.drain(..ready);
            self.send_text(text);
        }
    }

    /// Sends the text that was held back.
    pub(crate) fn flush_text(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.pending.is_empty() {
            let text = self.frame.redactor.text(&state.pending).into_owned();
            state.pending.clear();
            self.send_text(text);
        }
    }

    fn send_text(&self, text: String) {
        self.frame.emit(RunEventKind::StepText {
            node_id: self.node_id.clone(),
            text,
        });
    }

    /// The lines so far, redacted with everything learned since they were written.
    pub(crate) fn logs(&self) -> Vec<LogEntry> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state
            .logs
            .iter()
            .map(|entry| self.frame.redactor.entry(entry))
            .collect()
    }
}

/// The [`NodeContext`] of one attempt of one step.
pub(crate) struct StepContext {
    shared: Arc<RunShared>,
    node_index: usize,
    node: Arc<dyn Node>,
    items: Arc<[Item]>,
    steps: Arc<BTreeMap<String, StepData>>,
    io: Arc<StepIo>,
    cancel: CancellationToken,
    /// Child runs this attempt started and waits for.
    children: Arc<Mutex<Vec<RunId>>>,
    /// The resume token of this attempt, created on first use.
    resume: Arc<Mutex<Option<ResumeToken>>>,
}

impl StepContext {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        shared: Arc<RunShared>,
        node_index: usize,
        node: Arc<dyn Node>,
        items: Arc<[Item]>,
        steps: Arc<BTreeMap<String, StepData>>,
        io: Arc<StepIo>,
        cancel: CancellationToken,
        children: Arc<Mutex<Vec<RunId>>>,
        resume: Arc<Mutex<Option<ResumeToken>>>,
    ) -> Self {
        Self {
            shared,
            node_index,
            node,
            items,
            steps,
            io,
            cancel,
            children,
            resume,
        }
    }

    fn spec(&self) -> &NodeSpec {
        &self.shared.frame.workflow.nodes[self.node_index]
    }

    fn scope(&self, index: usize) -> Scope {
        let shared = &self.shared;
        let now = shared
            .frame
            .services
            .clock
            .now()
            .with_timezone(&shared.tz)
            .fixed_offset();
        Scope {
            items: Arc::clone(&self.items),
            index,
            steps: Arc::clone(&self.steps),
            run: ScopeRun {
                id: shared.info.run_id,
                mode: shared.info.mode,
                started_at: shared.info.started_at.with_timezone(&Utc).fixed_offset(),
            },
            workflow: ScopeWorkflow {
                id: shared.info.workflow_id,
                name: shared.info.workflow_name.clone(),
            },
            vars: Arc::clone(&shared.vars),
            now,
            cancel: self.cancel.clone(),
        }
    }

    /// Adds the lines a failed script wrote and returns the error without them.
    fn script_error(&self, mut error: ScriptError) -> NodeError {
        for entry in std::mem::take(&mut error.logs) {
            self.io.log(entry.level, &entry.message);
        }
        error.into()
    }
}

#[async_trait]
impl NodeContext for StepContext {
    fn run(&self) -> &RunInfo {
        &self.shared.info
    }

    fn node(&self) -> &NodeSpec {
        self.spec()
    }

    async fn params(&self, item_index: usize) -> Result<Value, NodeError> {
        let scope = self.scope(item_index);
        resolve_params(
            &*self.shared.frame.services.script,
            self.node.descriptor(),
            &self.spec().params,
            &scope,
        )
        .await
        .map_err(|error| self.script_error(error))
    }

    async fn credential(&self, id: &str) -> Result<Credential, NodeError> {
        let credential = self.shared.frame.services.credentials.get(id).await?;
        self.shared.frame.redactor.learn(&credential);
        Ok(credential)
    }

    async fn run_script(
        &self,
        source: &str,
        item_index: Option<usize>,
    ) -> Result<Value, NodeError> {
        let scope = self.scope(item_index.unwrap_or(0));
        match self.shared.frame.services.script.run(source, &scope).await {
            Ok(output) => {
                for entry in output.logs {
                    self.io.log(entry.level, &entry.message);
                }
                Ok(output.value)
            }
            Err(error) => Err(self.script_error(error)),
        }
    }

    async fn run_workflow(
        &self,
        id: WorkflowId,
        items: Vec<Item>,
        wait: bool,
    ) -> Result<ChildRun, NodeError> {
        let child = crate::subworkflow::start_child(
            &self.shared.frame.services,
            &self.shared.info,
            &self.spec().id,
            id,
            items,
            wait,
        )
        .await?;
        if let ChildRun::Waiting(child_id) = &child {
            self.children
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(*child_id);
        }
        Ok(child)
    }

    async fn respond(&self, response: TriggerResponse) -> Result<(), NodeError> {
        let response = self.shared.frame.redactor.response(&response);
        let first = {
            let mut reporter = self
                .shared
                .frame
                .reporter
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            reporter
                .as_mut()
                .is_some_and(|reporter| reporter.respond(response))
        };
        if !first {
            self.io.log(
                LogLevel::Warn,
                "The run already sent a response. This one was ignored.",
            );
        }
        Ok(())
    }

    async fn resume_url(&self) -> Result<String, NodeError> {
        let token = {
            let mut slot = self.resume.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.is_none() {
                *slot = Some(ResumeToken::generate());
            }
            slot.as_ref().map(|token| token.text.clone())
        };
        let Some(token) = token else {
            return Err(NodeError::new(
                "resume_unavailable",
                "The resume link could not be created.",
            ));
        };
        let base = self.shared.frame.services.inner().map_or_else(
            || crate::launcher::DEFAULT_PUBLIC_URL.to_owned(),
            |inner| inner.public_url(),
        );
        Ok(format!("{}/resume/{token}", base.trim_end_matches('/')))
    }

    fn chat_store(&self) -> &dyn ChatStore {
        &*self.shared.frame.services.store
    }

    fn http(&self) -> &reqwest::Client {
        &self.shared.frame.services.http
    }

    fn stream_text(&self, text: &str) {
        self.io.text(text);
    }

    fn log(&self, level: LogLevel, message: &str) {
        self.io.log(level, message);
    }

    fn cancelled(&self) -> &CancellationToken {
        &self.cancel
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn redactor(values: &[&str]) -> Redactor {
        let redactor = Redactor::default();
        for value in values {
            redactor.learn_value(value);
        }
        redactor
    }

    #[test]
    fn replaces_a_secret_inside_longer_text_and_keys() {
        let r = redactor(&["s3cr3t-token"]);
        assert_eq!(
            r.text("Bearer s3cr3t-token and s3cr3t-token again"),
            "Bearer [redacted] and [redacted] again"
        );
        let value = json!({ "s3cr3t-token": ["x s3cr3t-token y", 5, null] });
        assert_eq!(
            r.value(&value),
            json!({ "[redacted]": ["x [redacted] y", 5, null] })
        );
    }

    #[test]
    fn leaves_short_and_blank_values_alone() {
        let r = redactor(&["", "   ", "1", "true", "admin", "12345"]);
        let text = "admin said true to 1 and 12345   ";
        assert_eq!(r.text(text), text);
    }

    #[test]
    fn replaces_the_json_escaped_form() {
        let r = redactor(&["line one\nline \"two\""]);
        assert_eq!(
            r.text(r#"{"v":"line one\nline \"two\""}"#),
            r#"{"v":"[redacted]"}"#
        );
    }

    #[test]
    fn longer_secrets_win_over_the_ones_they_contain() {
        let r = redactor(&["abcdef", "abcdef123456"]);
        assert_eq!(r.text("x abcdef123456 y"), "x [redacted] y");
    }

    #[test]
    fn holds_back_only_what_may_become_a_secret() {
        let r = redactor(&["secretvalue"]);
        assert_eq!(r.held_back("nothing here"), 0);
        assert_eq!(r.held_back("hello secr"), 4);
        assert_eq!(r.held_back("hello s"), 1);
        assert_eq!(r.held_back("hello secretvalue"), 0);
    }

    #[test]
    fn errors_and_responses_are_redacted_everywhere() {
        let r = redactor(&["abcdef-key"]);
        let error = NodeError::new("code", "failed with abcdef-key")
            .with_details(json!({ "header": "Bearer abcdef-key" }));
        let error = r.error(&error);
        assert!(!format!("{error:?}").contains("abcdef-key"));
        let response = TriggerResponse {
            status: 200,
            headers: vec![("x".into(), "abcdef-key".into())],
            body: ResponseBody::Text("abcdef-key".into()),
        };
        assert!(!format!("{:?}", r.response(&response)).contains("abcdef-key"));
    }
}
