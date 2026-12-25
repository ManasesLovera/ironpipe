//! Child workflow runs.
//!
//! [`run_workflow`](ironpipe_core::NodeContext::run_workflow) starts the published
//! version of another workflow, runs it with the items the step gives, and links it to
//! the calling run through [`ParentRun`]. A caller that waits is suspended with
//! [`SuspendKind::ChildRun`](ironpipe_core::SuspendKind::ChildRun) and continued when
//! the last child ends, also when the app restarted in between. Cancelling a run
//! cancels its child runs, and a run never calls a workflow that is already one of its
//! callers, nor descends past [`MAX_CHILD_DEPTH`] levels.

use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};

use ironpipe_core::{
    ChildRun, EngineError, Item, NodeError, ParamKind, ParentRun, ResumeData, RunId, RunInfo,
    RunLauncher, RunRequest, RunResult, RunStatus, StepStatus, WorkflowId,
    limits::MAX_CHILD_DEPTH,
    store::{RunState, StoreError},
};
use serde_json::Value;

use crate::{
    launcher::Inner,
    suspend::{ChildResult, PendingStart, StartMode, child_payload, last_output},
};

/// How many runs of a parent are fetched at a time when cancelling its children.
const CHILD_PAGE: u32 = 200;

/// Most steps followed when looking for the ancestors of a run.
const MAX_ANCESTORS: usize = 64;

/// Starts the published version of the workflow `id` for the step `node_id` of the
/// run described by `parent`.
///
/// With `wait`, the step must suspend and the child is listed in the suspension; the
/// caller returns [`ChildRun::Waiting`]. Without it, the caller gets
/// [`ChildRun::Started`] and the child continues on its own.
pub(crate) async fn start_child(
    services: &crate::context::Services,
    parent: &RunInfo,
    node_id: &str,
    id: WorkflowId,
    items: Vec<Item>,
    wait: bool,
) -> Result<ChildRun, NodeError> {
    if parent.depth >= MAX_CHILD_DEPTH {
        return Err(NodeError::new(
            "max_depth",
            format!(
                "Workflows can only call each other {MAX_CHILD_DEPTH} levels deep. This workflow is already at level {}.",
                parent.depth
            ),
        ));
    }
    let ancestors = ancestor_workflows(services, parent).await?;
    if ancestors.contains(&id) {
        return Err(recursion_error());
    }
    let record = services
        .store
        .get_workflow(id)
        .await
        .map_err(NodeError::from)?
        .ok_or_else(|| {
            NodeError::new(
                "workflow_not_found",
                format!("The workflow {id} does not exist."),
            )
        })?;
    let Some(version_id) = record.published_version_id else {
        return Err(NodeError::new(
            "workflow_not_published",
            format!("The workflow {:?} is not published.", record.draft.name),
        ));
    };
    let Some(version) = services
        .store
        .get_version(version_id)
        .await
        .map_err(NodeError::from)?
    else {
        return Err(NodeError::new(
            "workflow_not_published",
            format!("The workflow {:?} is not published.", record.draft.name),
        ));
    };
    let definition = version.definition;
    if calls_ancestor(services, &definition, id, &ancestors) {
        return Err(recursion_error());
    }
    let Some(trigger_node) = definition
        .nodes
        .iter()
        .find(|spec| spec.node_type == "trigger.workflow_call")
        .map(|spec| spec.id.clone())
    else {
        return Err(NodeError::new(
            "no_workflow_trigger",
            format!(
                "The workflow {:?} has no trigger for calls from another workflow. Add the Run from another workflow trigger and publish it again.",
                definition.name
            ),
        ));
    };
    let Some(inner) = services.inner() else {
        return Err(NodeError::new(
            "engine_unavailable",
            "The engine is not running.",
        ));
    };
    let child_id = RunId::new();
    let request = RunRequest {
        run_id: child_id,
        workflow_id: id,
        version_id: Some(version_id),
        definition,
        trigger_node,
        mode: parent.mode,
        input: items,
        target_node: None,
        reuse: BTreeMap::new(),
        parent: Some(ParentRun {
            run_id: parent.run_id,
            node_id: node_id.to_owned(),
            depth: parent.depth + 1,
        }),
        dedupe_key: None,
    };
    let handle = crate::launcher::Engine::from_inner(inner)
        .start(request)
        .await
        .map_err(start_error)?;
    // The child continues on its own; its result reaches the parent through the
    // suspension, not through this handle.
    drop(handle);
    if wait {
        Ok(ChildRun::Waiting(child_id))
    } else {
        Ok(ChildRun::Started(child_id))
    }
}

fn recursion_error() -> NodeError {
    NodeError::new(
        "recursion",
        "A workflow cannot call itself, directly or through the workflows that called it.",
    )
}

fn start_error(error: EngineError) -> NodeError {
    match error {
        EngineError::Invalid { message, issues } => {
            let first = issues
                .first()
                .map(|issue| format!(" {}. {}", issue.path, issue.message))
                .unwrap_or_default();
            NodeError::new("workflow_invalid", format!("{message}{first}"))
        }
        EngineError::NotFound(message) => NodeError::new(
            "workflow_not_found",
            format!("The workflow to call was not found: {message}."),
        ),
        EngineError::Conflict(message) => NodeError::new("child_conflict", message),
        EngineError::ShuttingDown => NodeError::new(
            "engine_shutting_down",
            "The engine is shutting down and cannot start another workflow.",
        ),
        EngineError::Store(error) => NodeError::from(error),
        other => NodeError::new(
            "child_start_failed",
            format!("The other workflow could not be started: {other}"),
        ),
    }
}

/// The workflow of the run and of every run that called it.
async fn ancestor_workflows(
    services: &crate::context::Services,
    parent: &RunInfo,
) -> Result<Vec<WorkflowId>, NodeError> {
    let mut workflows = vec![parent.workflow_id];
    let mut next = Some(parent.run_id);
    let mut followed = 0;
    while let Some(run_id) = next {
        followed += 1;
        if followed > MAX_ANCESTORS {
            break;
        }
        let Some(state) = services
            .store
            .load_run(run_id)
            .await
            .map_err(NodeError::from)?
        else {
            break;
        };
        let run = state.run.run;
        if !workflows.contains(&run.workflow_id) {
            workflows.push(run.workflow_id);
        }
        next = run.parent.map(|parent| parent.run_id);
    }
    Ok(workflows)
}

/// Whether the definition of the called workflow names, in a workflow parameter, the
/// workflow itself or one of its callers. Only literal IDs are seen; a value that is
/// an expression is checked again when it is resolved, before the child starts.
fn calls_ancestor(
    services: &crate::context::Services,
    definition: &ironpipe_core::Workflow,
    id: WorkflowId,
    ancestors: &[WorkflowId],
) -> bool {
    for node in &definition.nodes {
        let Some(registered) = services.registry.get(&node.node_type, node.type_version) else {
            continue;
        };
        for field in &registered.descriptor().params {
            if field.kind != ParamKind::Workflow {
                continue;
            }
            let Some(text) = node.params.get(field.key).and_then(Value::as_str) else {
                continue;
            };
            if text.contains("{{") {
                continue;
            }
            let Ok(target) = text.parse::<WorkflowId>() else {
                continue;
            };
            if target == id || ancestors.contains(&target) {
                return true;
            }
        }
    }
    false
}

/// The results of `children`, or `None` while one of them has not ended. The child
/// `current` is taken from memory, so a run whose result is about to be discarded is
/// still seen.
async fn child_results(
    inner: &Inner,
    children: &[RunId],
    current: Option<(RunId, &RunResult)>,
) -> Result<Option<Vec<ChildResult>>, StoreError> {
    let mut results = Vec::with_capacity(children.len());
    for &child in children {
        if let Some((id, result)) = current
            && id == child
        {
            results.push(ChildResult {
                run_id: child,
                status: result.status,
                output: result.output.clone(),
                error: result.error.clone(),
            });
            continue;
        }
        let Some(state) = inner.services.store.load_run(child).await? else {
            // A child is kept until its waiting parent ends, so this only happens when
            // the run was deleted on purpose. Report it as missing, not as cancelled.
            results.push(ChildResult {
                run_id: child,
                status: RunStatus::Failed,
                output: Vec::new(),
                error: Some(ironpipe_core::RunError {
                    node_id: None,
                    error: NodeError::new(
                        "child_missing",
                        "The called workflow's run was not found.",
                    ),
                }),
            });
            continue;
        };
        if !state.run.status.is_terminal() {
            return Ok(None);
        }
        results.push(ChildResult {
            run_id: child,
            status: state.run.status,
            output: last_output(&state.steps),
            error: state.run.error,
        });
    }
    Ok(Some(results))
}

/// Continues the parent runs that were waiting for `child`, which just ended. Call
/// with the engine's control lock held.
pub(crate) async fn notify_parent_locked(inner: &Inner, child: RunId, result: &RunResult) {
    let store = &inner.services.store;
    let suspensions = match store.find_by_child(child).await {
        Ok(suspensions) => suspensions,
        Err(error) => {
            tracing::warn!(run = %child, %error, "could not look up the callers waiting for the run");
            return;
        }
    };
    for suspension in suspensions {
        let results =
            match child_results(inner, &suspension.child_run_ids, Some((child, result))).await {
                Ok(Some(results)) => results,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(run = %child, %error, "could not read the children of a call");
                    continue;
                }
            };
        let parent = match store.load_run(suspension.run_id).await {
            Ok(Some(state)) if !state.run.status.is_terminal() => state,
            Ok(_) => continue,
            Err(error) => {
                tracing::warn!(run = %suspension.run_id, %error, "could not read the calling run");
                continue;
            }
        };
        let Some(step) = parent
            .steps
            .iter()
            .find(|step| step.node_id == suspension.node_id && step.status == StepStatus::Waiting)
        else {
            continue;
        };
        let data = ResumeData::ChildFinished(child_payload(&results));
        let now = inner.services.clock.now();
        match store
            .claim(
                &ironpipe_core::store::ClaimKey::Id(suspension.id),
                data.clone(),
                now,
            )
            .await
        {
            Ok(ironpipe_core::store::ClaimOutcome::Claimed(_claimed)) => {
                let job = PendingStart {
                    node_id: suspension.node_id.clone(),
                    seq: step.seq,
                    input: step.input.clone(),
                    attempts: step.attempts,
                    started_at: step.started_at,
                    mode: StartMode::Resume { data },
                };
                if let Err(error) = inner.continue_or_push_locked(parent, vec![job]).await {
                    tracing::warn!(run = %suspension.run_id, %error, "could not continue the calling run");
                }
                inner
                    .cleanup_discardable_children_locked(suspension.run_id)
                    .await;
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(run = %suspension.run_id, %error, "could not claim the call suspension");
            }
        }
    }
}

/// Claims the suspensions of `state` that wait for child runs that have all ended and
/// returns the resumes they cause. Works at startup and while the run is active.
pub(crate) async fn ready_child_jobs(inner: &Inner, state: &RunState) -> Vec<PendingStart> {
    let run_id = state.run.run.id;
    let suspensions = match inner.services.store.list_suspensions(run_id).await {
        Ok(suspensions) => suspensions,
        Err(error) => {
            tracing::warn!(run = %run_id, %error, "could not list the waits of the run");
            return Vec::new();
        }
    };
    let mut jobs = Vec::new();
    for suspension in suspensions.iter() {
        if suspension.claimed_at.is_some()
            || suspension.cancelled_at.is_some()
            || suspension.child_run_ids.is_empty()
            || !crate::suspend::is_latest_for_node(suspension, &suspensions)
        {
            continue;
        }
        let results = match child_results(inner, &suspension.child_run_ids, None).await {
            Ok(Some(results)) => results,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(run = %run_id, %error, "could not read the children of a wait");
                continue;
            }
        };
        let Some(step) = state
            .steps
            .iter()
            .find(|step| step.node_id == suspension.node_id && step.status == StepStatus::Waiting)
        else {
            continue;
        };
        let data = ResumeData::ChildFinished(child_payload(&results));
        let now = inner.services.clock.now();
        match inner
            .services
            .store
            .claim(
                &ironpipe_core::store::ClaimKey::Id(suspension.id),
                data.clone(),
                now,
            )
            .await
        {
            Ok(ironpipe_core::store::ClaimOutcome::Claimed(_claimed)) => {
                jobs.push(PendingStart {
                    node_id: suspension.node_id.clone(),
                    seq: step.seq,
                    input: step.input.clone(),
                    attempts: step.attempts,
                    started_at: step.started_at,
                    mode: StartMode::Resume { data },
                });
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(run = %run_id, %error, "could not claim a call suspension");
            }
        }
    }
    if !jobs.is_empty() {
        inner.cleanup_discardable_children_locked(run_id).await;
    }
    jobs
}

/// Continues a run whose freshly created suspension `suspended` waits only for child
/// runs that have already ended. The claim and the resume happen under the control
/// lock, so the child cannot slip in between.
#[allow(clippy::type_complexity)]
pub(crate) fn resume_if_children_finished<'a>(
    inner: &'a Arc<Inner>,
    run_id: RunId,
    suspended: &'a ironpipe_core::store::Suspension,
    job: PendingStart,
) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        let _guard = inner.control.lock().await;
        let results = match child_results(inner, &suspended.child_run_ids, None).await {
            Ok(Some(results)) => results,
            _ => return,
        };
        let data = ResumeData::ChildFinished(child_payload(&results));
        let now = inner.services.clock.now();
        let Ok(ironpipe_core::store::ClaimOutcome::Claimed(_claimed)) = inner
            .services
            .store
            .claim(
                &ironpipe_core::store::ClaimKey::Id(suspended.id),
                data.clone(),
                now,
            )
            .await
        else {
            return;
        };
        let job = PendingStart {
            mode: StartMode::Resume { data },
            ..job
        };
        let Ok(Some(parent)) = inner.services.store.load_run(run_id).await else {
            return;
        };
        if let Err(error) = inner.continue_or_push_locked(parent, vec![job]).await {
            tracing::warn!(run = %run_id, %error, "could not continue a run whose children already ended");
        }
        inner.cleanup_discardable_children_locked(run_id).await;
    })
}

/// Cancels every child run of `root` that has not ended. Call with the control lock
/// held. An executing child is stopped through its cancellation token and cancels its
/// own children when it ends; any other child is cancelled here and its children are
/// followed in turn.
pub(crate) async fn cancel_descendants_locked(inner: &Inner, root: RunId) {
    let mut stack = vec![root];
    while let Some(parent) = stack.pop() {
        let mut after = None;
        loop {
            let filter = ironpipe_core::store::RunFilter {
                parent_run_id: Some(parent),
                statuses: vec![RunStatus::Queued, RunStatus::Running, RunStatus::Waiting],
                after,
                limit: CHILD_PAGE,
                ..Default::default()
            };
            let page = match inner.services.store.list_runs(&filter).await {
                Ok(page) => page,
                Err(error) => {
                    tracing::warn!(run = %parent, %error, "could not list the child runs to cancel");
                    break;
                }
            };
            for summary in &page.runs {
                match inner.cancel_one_locked(summary.id).await {
                    Ok(true) => stack.push(summary.id),
                    Ok(false) => {}
                    Err(error) => {
                        tracing::debug!(run = %summary.id, %error, "a child run was already ending");
                    }
                }
            }
            match page.next {
                Some(cursor) => after = Some(cursor),
                None => break,
            }
        }
        inner.cleanup_discardable_children_locked(parent).await;
    }
}
