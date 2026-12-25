//! Bounded worker-pool QuickJS script engine.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use ironpipe_core::limits::{EXPRESSION, SCRIPT, ScriptLimits};
use ironpipe_core::{Scope, ScriptEngine, ScriptError, ScriptErrorKind, ScriptOutput};
use rquickjs::context::{EvalOptions, intrinsic};
use rquickjs::promise::PromiseState;
use rquickjs::{CatchResultExt, Context, Ctx, Promise, Runtime, Type, Value as JsValue};
use serde_json::{Map, Value as JsonValue};
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::console::{LogBuffer, install_console};
use crate::convert::{ConvertGuard, js_to_json, js_value_to_template_string};
use crate::error::{
    SourceOffset, StopFlag, StopReason, map_caught_error, map_js_error, reclassify_oom,
};
use crate::scope::bind_scope;
use crate::template::{TemplatePart, as_single_expression, parse_template};

/// Default maximum JavaScript stack size per evaluation (512 KiB).
///
/// Worker threads spawn with an 8 MiB OS stack so QuickJS catches deep recursion
/// cleanly before native stack overflow can occur.
const DEFAULT_MAX_STACK_SIZE: usize = 512 * 1024;

/// OS stack size for each dedicated QuickJS worker thread (8 MiB).
const WORKER_STACK_SIZE: usize = 8 * 1024 * 1024;

/// Maximum total bytes captured from `console.log` per evaluation (1 MiB).
const MAX_LOG_BYTES: usize = 1024 * 1024;

/// Grace period after a job's deadline before the pool retires an unresponsive worker.
///
/// QuickJS normally stops via its interrupt handler right after the deadline. This
/// catches native C loops (such as `Array.prototype.join`) that do not poll interrupts.
const POOL_TIMEOUT_GRACE: Duration = Duration::from_millis(200);

/// Filename passed to QuickJS for scripts.
const SCRIPT_FILENAME: &str = "script.js";

/// Filename passed to QuickJS for template expressions.
const EXPR_FILENAME: &str = "expression.js";

/// Configuration for [`QuickJsEngine`].
#[derive(Debug, Clone)]
pub struct QuickJsConfig {
    /// Number of dedicated blocking worker threads.
    pub workers: usize,
    /// Maximum number of queued evaluations waiting for a worker.
    pub max_queued: usize,
    /// Maximum JavaScript call stack size in bytes.
    pub max_stack_size: usize,
    /// Maximum total bytes captured from `console.log` per run.
    pub max_log_bytes: usize,
}

impl Default for QuickJsConfig {
    fn default() -> Self {
        let workers = thread::available_parallelism()
            .map(|n| n.get().clamp(1, 4))
            .unwrap_or(2);
        Self {
            workers,
            max_queued: workers * 16,
            max_stack_size: DEFAULT_MAX_STACK_SIZE,
            max_log_bytes: MAX_LOG_BYTES,
        }
    }
}

enum JobKind {
    Resolve { template: JsonValue },
    Run { source: String },
}

enum JobOutcome {
    Resolve(Result<JsonValue, ScriptError>),
    Run(Result<ScriptOutput, ScriptError>),
}

struct Job {
    kind: JobKind,
    scope: Scope,
    limits: ScriptLimits,
    stop: Arc<StopFlag>,
    log_buffer: LogBuffer,
    retired: Arc<AtomicBool>,
    started: oneshot::Sender<Instant>,
    reply: oneshot::Sender<JobOutcome>,
}

struct PoolState {
    rx: Arc<tokio::sync::Mutex<mpsc::Receiver<Job>>>,
    max_stack_size: usize,
    max_retired: usize,
    retired_threads: AtomicUsize,
    next_worker_id: AtomicUsize,
}

struct RetiredWorkerGuard(Arc<PoolState>);

impl Drop for RetiredWorkerGuard {
    fn drop(&mut self) {
        self.0.retired_threads.fetch_sub(1, Ordering::AcqRel);
    }
}

impl PoolState {
    fn spawn_worker(self: &Arc<Self>) -> bool {
        let idx = self.next_worker_id.fetch_add(1, Ordering::Relaxed);
        let state = Arc::clone(self);
        let spawn_result = thread::Builder::new()
            .name(format!("ironpipe-qjs-{idx}"))
            .stack_size(WORKER_STACK_SIZE)
            .spawn(move || {
                loop {
                    let job = {
                        let mut guard = state.rx.blocking_lock();
                        guard.blocking_recv()
                    };
                    let Some(job) = job else {
                        break;
                    };
                    if job.reply.is_closed() || job.scope.cancel.is_cancelled() {
                        let err = ScriptError {
                            kind: ScriptErrorKind::Cancelled,
                            message: "Script was cancelled".to_owned(),
                            line: None,
                            column: None,
                            logs: job.log_buffer.take(),
                        };
                        let outcome = match job.kind {
                            JobKind::Resolve { .. } => JobOutcome::Resolve(Err(err)),
                            JobKind::Run { .. } => JobOutcome::Run(Err(err)),
                        };
                        let _ = job.reply.send(outcome);
                        continue;
                    }
                    let outcome = execute_job(
                        job.kind,
                        &job.scope,
                        job.limits,
                        state.max_stack_size,
                        job.started,
                        &job.stop,
                        &job.log_buffer,
                    );
                    let _ = job.reply.send(outcome);
                    if job.retired.load(Ordering::Acquire) {
                        // Caller already retired this worker and spawned a replacement.
                        let _guard = RetiredWorkerGuard(Arc::clone(&state));
                        break;
                    }
                }
            });
        if let Err(err) = spawn_result {
            tracing::error!(worker = idx, error = %err, "failed to spawn QuickJS worker thread");
            return false;
        }
        true
    }

    fn retire_and_replace(self: &Arc<Self>, job_retired: &AtomicBool) {
        if !job_retired.swap(true, Ordering::AcqRel) {
            self.retired_threads.fetch_add(1, Ordering::AcqRel);
            self.spawn_worker();
        }
    }
}

/// Sandboxed QuickJS implementation of [`ScriptEngine`].
///
/// Runs every evaluation on a bounded pool of dedicated OS threads using a fresh
/// QuickJS runtime and context so no state leaks between runs and stuck scripts
/// cannot block the async runtime.
#[derive(Clone)]
pub struct QuickJsEngine {
    tx: mpsc::Sender<Job>,
    pool: Arc<PoolState>,
    permits: Arc<Semaphore>,
    max_log_bytes: usize,
}

impl std::fmt::Debug for QuickJsEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuickJsEngine")
            .field("available_slots", &self.permits.available_permits())
            .field(
                "retired_threads",
                &self.pool.retired_threads.load(Ordering::Relaxed),
            )
            .finish()
    }
}

impl Default for QuickJsEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl QuickJsEngine {
    /// Creates an engine with [`QuickJsConfig::default`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(QuickJsConfig::default())
    }

    /// Creates an engine with custom pool and safety limits.
    #[must_use]
    pub fn with_config(config: QuickJsConfig) -> Self {
        let workers = config.workers.max(1);
        let max_queued = config.max_queued.max(workers);
        let max_stack_size = config.max_stack_size;
        let max_log_bytes = config.max_log_bytes;
        let max_retired = workers.saturating_mul(4).max(4);

        let (tx, rx) = mpsc::channel::<Job>(max_queued);
        let pool = Arc::new(PoolState {
            rx: Arc::new(tokio::sync::Mutex::new(rx)),
            max_stack_size,
            max_retired,
            retired_threads: AtomicUsize::new(0),
            next_worker_id: AtomicUsize::new(0),
        });

        for _ in 0..workers {
            pool.spawn_worker();
        }

        Self {
            tx,
            pool,
            permits: Arc::new(Semaphore::new(max_queued)),
            max_log_bytes,
        }
    }

    async fn submit(
        &self,
        kind: JobKind,
        scope: &Scope,
        limits: ScriptLimits,
    ) -> Result<JobOutcome, ScriptError> {
        if scope.cancel.is_cancelled() {
            return Err(ScriptError::new(
                ScriptErrorKind::Cancelled,
                "Script was cancelled",
            ));
        }

        if self.pool.retired_threads.load(Ordering::Acquire) >= self.pool.max_retired {
            return Err(ScriptError::new(
                ScriptErrorKind::Runtime,
                "Script worker pool is saturated by unresponsive workers",
            ));
        }

        let permit = tokio::select! {
            biased;
            () = scope.cancel.cancelled() => {
                return Err(ScriptError::new(
                    ScriptErrorKind::Cancelled,
                    "Script was cancelled",
                ));
            }
            res = Arc::clone(&self.permits).acquire_owned() => {
                res.map_err(|_| ScriptError::new(ScriptErrorKind::Runtime, "Script engine is shut down"))?
            }
        };

        if self.pool.retired_threads.load(Ordering::Acquire) >= self.pool.max_retired {
            return Err(ScriptError::new(
                ScriptErrorKind::Runtime,
                "Script worker pool is saturated by unresponsive workers",
            ));
        }

        let stop = Arc::new(StopFlag::new());
        let log_buffer = LogBuffer::new(self.max_log_bytes.min(limits.output_bytes));
        let retired = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = oneshot::channel();
        let (reply_tx, mut reply_rx) = oneshot::channel();

        let job = Job {
            kind,
            scope: scope.clone(),
            limits,
            stop: Arc::clone(&stop),
            log_buffer: log_buffer.clone(),
            retired: Arc::clone(&retired),
            started: started_tx,
            reply: reply_tx,
        };

        if self.tx.send(job).await.is_err() {
            return Err(ScriptError::new(
                ScriptErrorKind::Runtime,
                "Script engine is shut down",
            ));
        }

        // Wait until a worker begins executing the job so queued time does not
        // prematurely retire a healthy worker.
        let exec_deadline = tokio::select! {
            biased;
            () = scope.cancel.cancelled() => {
                stop.set(StopReason::Cancelled);
                drop(permit);
                return Err(ScriptError {
                    kind: ScriptErrorKind::Cancelled,
                    message: "Script was cancelled".to_owned(),
                    line: None,
                    column: None,
                    logs: log_buffer.take(),
                });
            }
            started = started_rx => {
                match started {
                    Ok(deadline) => deadline,
                    Err(_) => {
                        return reply_rx.await.map_err(|_| {
                            ScriptError::new(
                                ScriptErrorKind::Runtime,
                                "Script worker exited unexpectedly",
                            )
                        });
                    }
                }
            }
        };

        let hard_deadline = tokio::time::Instant::from_std(exec_deadline + POOL_TIMEOUT_GRACE);
        let outcome = tokio::select! {
            biased;
            res = &mut reply_rx => {
                res.map_err(|_| ScriptError::new(ScriptErrorKind::Runtime, "Script worker exited unexpectedly"))?
            }
            () = scope.cancel.cancelled() => {
                stop.set(StopReason::Cancelled);
                // Give the interrupt handler a brief grace window to exit cleanly.
                match tokio::time::timeout(POOL_TIMEOUT_GRACE, &mut reply_rx).await {
                    Ok(Ok(outcome)) => outcome,
                    _ => {
                        self.pool.retire_and_replace(&retired);
                        drop(permit);
                        return Err(ScriptError {
                            kind: ScriptErrorKind::Cancelled,
                            message: "Script was cancelled".to_owned(),
                            line: None,
                            column: None,
                            logs: log_buffer.take(),
                        });
                    }
                }
            }
            () = tokio::time::sleep_until(hard_deadline) => {
                stop.set(StopReason::Timeout);
                if let Ok(outcome) = reply_rx.try_recv() {
                    outcome
                } else {
                    self.pool.retire_and_replace(&retired);
                    drop(permit);
                    return Err(ScriptError {
                        kind: ScriptErrorKind::Timeout,
                        message: "Script exceeded the time limit".to_owned(),
                        line: None,
                        column: None,
                        logs: log_buffer.take(),
                    });
                }
            }
        };
        drop(permit);
        Ok(outcome)
    }
}

#[async_trait]
impl ScriptEngine for QuickJsEngine {
    async fn resolve(&self, template: &JsonValue, scope: &Scope) -> Result<JsonValue, ScriptError> {
        // Fast path: skip the worker pool if there are no `{{` markers anywhere.
        if !contains_template(template) {
            return Ok(template.clone());
        }
        match self
            .submit(
                JobKind::Resolve {
                    template: template.clone(),
                },
                scope,
                EXPRESSION,
            )
            .await?
        {
            JobOutcome::Resolve(res) => res,
            JobOutcome::Run(_) => Err(ScriptError::new(
                ScriptErrorKind::Runtime,
                "Internal script engine mismatch",
            )),
        }
    }

    async fn run(&self, source: &str, scope: &Scope) -> Result<ScriptOutput, ScriptError> {
        match self
            .submit(
                JobKind::Run {
                    source: source.to_owned(),
                },
                scope,
                SCRIPT,
            )
            .await?
        {
            JobOutcome::Run(res) => res,
            JobOutcome::Resolve(_) => Err(ScriptError::new(
                ScriptErrorKind::Runtime,
                "Internal script engine mismatch",
            )),
        }
    }
}

fn contains_template(value: &JsonValue) -> bool {
    match value {
        JsonValue::String(s) => s.contains("{{"),
        JsonValue::Array(items) => items.iter().any(contains_template),
        JsonValue::Object(map) => map.values().any(contains_template),
        _ => false,
    }
}

fn execute_job(
    kind: JobKind,
    scope: &Scope,
    limits: ScriptLimits,
    max_stack_size: usize,
    started: oneshot::Sender<Instant>,
    stop: &Arc<StopFlag>,
    log_buffer: &LogBuffer,
) -> JobOutcome {
    let sandbox = build_sandbox(limits, max_stack_size, started, scope, stop, log_buffer);
    match kind {
        JobKind::Resolve { template } => {
            JobOutcome::Resolve(sandbox.and_then(|(rt, ctx, deadline)| {
                eval_template_job(
                    &template, rt, ctx, scope, limits, deadline, stop, log_buffer,
                )
            }))
        }
        JobKind::Run { source } => JobOutcome::Run(sandbox.and_then(|(rt, ctx, deadline)| {
            eval_script_job(&source, rt, ctx, scope, limits, deadline, stop, log_buffer)
        })),
    }
}

fn build_sandbox(
    limits: ScriptLimits,
    max_stack_size: usize,
    started: oneshot::Sender<Instant>,
    scope: &Scope,
    stop: &Arc<StopFlag>,
    log_buffer: &LogBuffer,
) -> Result<(Runtime, Context, Instant), ScriptError> {
    let rt = Runtime::new().map_err(|e| map_js_error(e, log_buffer.take()))?;
    rt.set_memory_limit(limits.memory_bytes);
    rt.set_max_stack_size(max_stack_size);

    // Build a restricted context without module loader, std/os, or Performance.
    let ctx = Context::builder()
        .with::<intrinsic::Date>()
        .with::<intrinsic::Eval>()
        .with::<intrinsic::RegExpCompiler>()
        .with::<intrinsic::RegExp>()
        .with::<intrinsic::Json>()
        .with::<intrinsic::Proxy>()
        .with::<intrinsic::MapSet>()
        .with::<intrinsic::TypedArrays>()
        .with::<intrinsic::Promise>()
        .with::<intrinsic::WeakRef>()
        .with::<intrinsic::DOMException>()
        .build(&rt)
        .map_err(|e| map_js_error(e, log_buffer.take()))?;

    let setup_result = ctx.with(|c| {
        install_console(&c, log_buffer).catch(&c).map_err(|err| {
            map_caught_error(
                &c,
                err,
                stop,
                SourceOffset::SCRIPT,
                SCRIPT_FILENAME,
                log_buffer.take(),
            )
        })?;
        bind_scope(&c, scope).catch(&c).map_err(|err| {
            map_caught_error(
                &c,
                err,
                stop,
                SourceOffset::SCRIPT,
                SCRIPT_FILENAME,
                log_buffer.take(),
            )
        })?;
        Ok::<(), ScriptError>(())
    });

    if let Err(err) = setup_result {
        let err = reclassify_oom(err, &rt, limits.memory_bytes);
        drop(ctx);
        drop(rt);
        return Err(err);
    }

    let deadline = Instant::now() + limits.time;
    let stop_flag = Arc::clone(stop);
    let cancel = scope.cancel.clone();
    rt.set_interrupt_handler(Some(Box::new(move || {
        if cancel.is_cancelled() {
            stop_flag.set(StopReason::Cancelled);
            return true;
        }
        if Instant::now() >= deadline {
            stop_flag.set(StopReason::Timeout);
            return true;
        }
        false
    })));
    let _ = started.send(deadline);

    Ok((rt, ctx, deadline))
}

#[allow(clippy::too_many_arguments)]
fn eval_script_job(
    source: &str,
    rt: Runtime,
    ctx: Context,
    scope: &Scope,
    limits: ScriptLimits,
    deadline: Instant,
    stop: &Arc<StopFlag>,
    log_buffer: &LogBuffer,
) -> Result<ScriptOutput, ScriptError> {
    // Wrap user source so top-level `return` works and line numbers shift by exactly 1.
    let wrapped = format!("(function(){{\n{source}\n}})()");
    let mut options = EvalOptions::default();
    options.global = true;
    options.strict = true;
    options.backtrace_barrier = false;
    options.promise = false;
    options.filename = Some(SCRIPT_FILENAME.to_owned());

    let result = ctx.with(|c| {
        let val: JsValue<'_> = c
            .eval_with_options(wrapped, options)
            .catch(&c)
            .map_err(|err| {
                map_caught_error(
                    &c,
                    err,
                    stop,
                    SourceOffset::SCRIPT,
                    SCRIPT_FILENAME,
                    log_buffer.take(),
                )
            })?;

        let final_val = drain_jobs_and_unwrap(
            &c,
            val,
            deadline,
            &scope.cancel,
            stop,
            SourceOffset::SCRIPT,
            SCRIPT_FILENAME,
            log_buffer,
        )?;

        let mut guard = ConvertGuard::new(limits.output_bytes, deadline, &scope.cancel, stop);
        let json = js_to_json(&c, &final_val, &mut guard).map_err(|mut e| {
            e.logs = log_buffer.take();
            e
        })?;

        Ok(ScriptOutput {
            value: json,
            logs: log_buffer.take(),
        })
    });

    let result = result.map_err(|err| reclassify_oom(err, &rt, limits.memory_bytes));
    drop(ctx);
    drop(rt);
    result
}

#[allow(clippy::too_many_arguments)]
fn eval_template_job(
    template: &JsonValue,
    rt: Runtime,
    ctx: Context,
    scope: &Scope,
    limits: ScriptLimits,
    deadline: Instant,
    stop: &Arc<StopFlag>,
    log_buffer: &LogBuffer,
) -> Result<JsonValue, ScriptError> {
    let mut guard = ConvertGuard::new(limits.output_bytes, deadline, &scope.cancel, stop);

    let result =
        ctx.with(|c| walk_template(&c, template, scope, deadline, stop, log_buffer, &mut guard));

    let result = result.map_err(|err| reclassify_oom(err, &rt, limits.memory_bytes));
    drop(ctx);
    drop(rt);
    result.map_err(|mut e| {
        if e.logs.is_empty() {
            e.logs = log_buffer.take();
        }
        e
    })
}

#[allow(clippy::too_many_arguments)]
fn walk_template<'js>(
    ctx: &Ctx<'js>,
    value: &JsonValue,
    scope: &Scope,
    deadline: Instant,
    stop: &Arc<StopFlag>,
    log_buffer: &LogBuffer,
    guard: &mut ConvertGuard<'_>,
) -> Result<JsonValue, ScriptError> {
    match value {
        JsonValue::String(text) if text.contains("{{") => {
            eval_template_string(ctx, text, scope, deadline, stop, log_buffer, guard)
        }
        JsonValue::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(walk_template(
                    ctx, item, scope, deadline, stop, log_buffer, guard,
                )?);
            }
            Ok(JsonValue::Array(out))
        }
        JsonValue::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(
                    k.clone(),
                    walk_template(ctx, v, scope, deadline, stop, log_buffer, guard)?,
                );
            }
            Ok(JsonValue::Object(out))
        }
        other => Ok(other.clone()),
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_template_string<'js>(
    ctx: &Ctx<'js>,
    text: &str,
    scope: &Scope,
    deadline: Instant,
    stop: &Arc<StopFlag>,
    log_buffer: &LogBuffer,
    guard: &mut ConvertGuard<'_>,
) -> Result<JsonValue, ScriptError> {
    let parts = parse_template(text)?;

    if let Some((source, line, column)) = as_single_expression(&parts) {
        let offset = SourceOffset::expression(line, column);
        let val = eval_expr(ctx, source, offset, scope, deadline, stop, log_buffer)?;
        return js_to_json(ctx, &val, guard);
    }

    let mut out = String::new();
    for part in parts {
        match part {
            TemplatePart::Literal(lit) => {
                if lit.len() > guard.remaining_bytes {
                    return Err(ScriptError::new(
                        ScriptErrorKind::OutputTooLarge,
                        format!(
                            "Expression output exceeded the {} byte limit",
                            guard.max_bytes
                        ),
                    ));
                }
                guard.remaining_bytes -= lit.len();
                out.push_str(lit);
            }
            TemplatePart::Expression {
                source,
                line,
                column,
            } => {
                let offset = SourceOffset::expression(line, column);
                let val = eval_expr(ctx, source, offset, scope, deadline, stop, log_buffer)?;
                let piece = js_value_to_template_string(ctx, &val, guard)?;
                out.push_str(&piece);
            }
        }
    }
    Ok(JsonValue::String(out))
}

#[allow(clippy::too_many_arguments)]
fn eval_expr<'js>(
    ctx: &Ctx<'js>,
    source: &str,
    offset: SourceOffset,
    scope: &Scope,
    deadline: Instant,
    stop: &Arc<StopFlag>,
    log_buffer: &LogBuffer,
) -> Result<JsValue<'js>, ScriptError> {
    let wrapped = format!("(\n{source}\n)");
    let mut options = EvalOptions::default();
    options.global = true;
    options.strict = true;
    options.backtrace_barrier = false;
    options.promise = false;
    options.filename = Some(EXPR_FILENAME.to_owned());
    let val: JsValue<'js> = ctx
        .eval_with_options(wrapped, options)
        .catch(ctx)
        .map_err(|err| {
            map_caught_error(ctx, err, stop, offset, EXPR_FILENAME, log_buffer.take())
        })?;

    drain_jobs_and_unwrap(
        ctx,
        val,
        deadline,
        &scope.cancel,
        stop,
        offset,
        EXPR_FILENAME,
        log_buffer,
    )
}

#[allow(clippy::too_many_arguments)]
fn drain_jobs_and_unwrap<'js>(
    ctx: &Ctx<'js>,
    val: JsValue<'js>,
    _deadline: Instant,
    cancel: &tokio_util::sync::CancellationToken,
    stop: &Arc<StopFlag>,
    offset: SourceOffset,
    filename: &str,
    log_buffer: &LogBuffer,
) -> Result<JsValue<'js>, ScriptError> {
    // Drain promise jobs without re-locking the `Runtime` mutex (already held by `ctx.with`).
    if cancel.is_cancelled() {
        stop.set(StopReason::Cancelled);
        return Err(ScriptError {
            kind: ScriptErrorKind::Cancelled,
            message: "Script was cancelled".to_owned(),
            line: None,
            column: None,
            logs: log_buffer.take(),
        });
    }
    if let Err(job_err) = ctx.drain_jobs() {
        let caught = match job_err.into_value(ctx) {
            Ok(exc_val) => rquickjs::CaughtError::from_error(ctx, ctx.throw(exc_val)),
            Err(err) => rquickjs::CaughtError::from_error(ctx, err),
        };
        return Err(map_caught_error(
            ctx,
            caught,
            stop,
            offset,
            filename,
            log_buffer.take(),
        ));
    }
    match stop.get() {
        StopReason::Timeout => {
            return Err(ScriptError {
                kind: ScriptErrorKind::Timeout,
                message: "Script exceeded the time limit".to_owned(),
                line: None,
                column: None,
                logs: log_buffer.take(),
            });
        }
        StopReason::Cancelled => {
            return Err(ScriptError {
                kind: ScriptErrorKind::Cancelled,
                message: "Script was cancelled".to_owned(),
                line: None,
                column: None,
                logs: log_buffer.take(),
            });
        }
        StopReason::None => {}
    }

    if val.type_of() == Type::Promise
        && let Ok(promise) = Promise::from_value(val.clone())
    {
        match promise.state() {
            PromiseState::Resolved => {
                return promise
                    .result::<JsValue<'js>>()
                    .unwrap_or_else(|| Ok(JsValue::new_undefined(ctx.clone())))
                    .catch(ctx)
                    .map_err(|err| {
                        map_caught_error(ctx, err, stop, offset, filename, log_buffer.take())
                    });
            }
            PromiseState::Rejected => {
                let err = promise
                    .result::<JsValue<'js>>()
                    .unwrap_or_else(|| Ok(JsValue::new_undefined(ctx.clone())))
                    .catch(ctx);
                return match err {
                    Err(caught) => Err(map_caught_error(
                        ctx,
                        caught,
                        stop,
                        offset,
                        filename,
                        log_buffer.take(),
                    )),
                    Ok(reason) => {
                        let caught = rquickjs::CaughtError::from_error(ctx, ctx.throw(reason));
                        Err(map_caught_error(
                            ctx,
                            caught,
                            stop,
                            offset,
                            filename,
                            log_buffer.take(),
                        ))
                    }
                };
            }
            PromiseState::Pending => {
                return Err(ScriptError {
                    kind: ScriptErrorKind::Runtime,
                    message: "Script returned an unresolved promise".to_owned(),
                    line: None,
                    column: None,
                    logs: log_buffer.take(),
                });
            }
        }
    }

    Ok(val)
}
