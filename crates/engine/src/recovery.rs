//! Recovery of interrupted runs.
//!
//! [`Engine::recover`] follows the recovery rules at startup, before the app accepts
//! new work:
//!
//! - Runs that were `queued` start normally.
//! - Runs that were `running` continue from their saved steps. A step that was in
//!   progress runs again only when its descriptor is `safe_to_repeat`; otherwise the
//!   run fails with code `interrupted`, because repeating it could send a message or
//!   charge a payment twice. A step whose suspension was claimed just before the crash
//!   continues with the data saved in the claim.
//! - Runs that were `waiting` stay waiting. A wait for child runs that had already
//!   ended, with no chance to wake its parent before the crash, is resumed.
//! - Suspensions whose claim was saved but whose step still waits (the crash hit
//!   between claim and resume) continue with the data saved in the claim.

use std::sync::Arc;

use ironpipe_core::{
    EngineError, NodeError, RunError, RunLauncher, RunRequest, RunStatus, StepStatus, Workflow,
    store::{RunFilter, RunRecord},
};

use crate::{
    context::RunFrame,
    launcher::{RECOVERY_PAGE, from_store},
    subworkflow,
    suspend::{self, PendingStart, StartMode},
};

impl crate::Engine {
    /// Recovers the runs and waits that a previous process left unfinished. Call it once
    /// at startup, before accepting work. The rules are described in the recovery
    /// module of this crate.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::ShuttingDown`] after [`crate::Engine::shutdown`], or a
    /// storage error when a run cannot be read.
    pub async fn recover(&self) -> Result<(), EngineError> {
        recover(&self.inner).await
    }
}

async fn recover(inner: &Arc<crate::launcher::Inner>) -> Result<(), EngineError> {
    if inner.is_shutting_down() {
        return Err(EngineError::ShuttingDown);
    }
    // A claim saved just before the crash: continue with the saved data.
    let pending = inner
        .services
        .store
        .claimed_pending()
        .await
        .map_err(from_store)?;
    for suspension in pending {
        let Some(data) = suspension.resume_data.clone() else {
            continue;
        };
        if let Err(error) = resume_claimed(inner, &suspension, data).await {
            tracing::warn!(
                run = %suspension.run_id,
                node = %suspension.node_id,
                %error,
                "could not continue a claimed wait during recovery"
            );
        }
    }
    // Queued runs start; running runs continue or fail as interrupted.
    let interrupted = inner
        .services
        .store
        .find_interrupted()
        .await
        .map_err(from_store)?;
    for record in interrupted {
        let run_id = record.run.id;
        if inner.is_active(run_id) {
            continue;
        }
        match record.status {
            RunStatus::Queued => recover_queued(inner, record).await,
            RunStatus::Running => recover_running(inner, run_id).await,
            _ => {}
        }
    }
    // Waiting runs stay waiting, unless a child wait already has its answer.
    recover_waiting_children(inner).await?;
    Ok(())
}

/// Continues a suspension that was claimed before the crash.
async fn resume_claimed(
    inner: &Arc<crate::launcher::Inner>,
    suspension: &ironpipe_core::store::Suspension,
    data: ironpipe_core::ResumeData,
) -> Result<(), EngineError> {
    let _guard = inner.control.lock().await;
    let Some(state) = inner
        .services
        .store
        .load_run(suspension.run_id)
        .await
        .map_err(from_store)?
    else {
        return Ok(());
    };
    if state.run.status.is_terminal() {
        return Ok(());
    }
    // A step that waited again has a newer suspension; the old claim is stale.
    let all = inner
        .services
        .store
        .list_suspensions(suspension.run_id)
        .await
        .map_err(from_store)?;
    if !suspend::is_latest_for_node(suspension, &all) {
        return Ok(());
    }
    let Some(step) = state
        .steps
        .iter()
        .find(|step| step.node_id == suspension.node_id && step.status == StepStatus::Waiting)
    else {
        return Ok(());
    };
    let job = PendingStart {
        node_id: suspension.node_id.clone(),
        seq: step.seq,
        input: step.input.clone(),
        attempts: step.attempts,
        started_at: step.started_at,
        mode: StartMode::Resume { data },
    };
    inner.continue_or_push_locked(state, vec![job]).await
}

/// Starts a queued run. A run that cannot start any more is failed.
async fn recover_queued(inner: &Arc<crate::launcher::Inner>, record: RunRecord) {
    let run = record.run;
    let request = RunRequest {
        run_id: run.id,
        workflow_id: run.workflow_id,
        version_id: run.version_id,
        definition: run.definition.clone(),
        trigger_node: run.trigger_node.clone(),
        mode: run.mode,
        input: run.input.clone(),
        target_node: run.target_node.clone(),
        reuse: run.reuse.clone(),
        parent: run.parent.clone(),
        dedupe_key: run.dedupe_key.clone(),
    };
    let engine = crate::Engine::from_inner(Arc::clone(inner));
    match engine.start(request).await {
        Ok(handle) => drop(handle),
        Err(error) => {
            tracing::warn!(run = %run.id, %error, "a queued run could not be started during recovery");
            fail_recovered(
                inner,
                run.id,
                RunError {
                    node_id: None,
                    error: NodeError::new("start_failed", error.to_string()),
                },
            )
            .await;
        }
    }
}

/// Continues a run that was executing when the app stopped.
async fn recover_running(inner: &Arc<crate::launcher::Inner>, run_id: ironpipe_core::RunId) {
    let _guard = inner.control.lock().await;
    if inner.is_active(run_id) {
        return;
    }
    let mut state = match inner.services.store.load_run(run_id).await {
        Ok(Some(state)) => state,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(run = %run_id, %error, "could not read an interrupted run");
            return;
        }
    };
    if state.run.status.is_terminal() {
        return;
    }
    let mut jobs = subworkflow::ready_child_jobs(inner, &state).await;
    // A resumed step that crashed during its resume continues with the saved data, but
    // only when the step is safe to repeat.
    let suspensions = match inner.services.store.list_suspensions(run_id).await {
        Ok(suspensions) => suspensions,
        Err(error) => {
            tracing::warn!(run = %run_id, %error, "could not list the waits of an interrupted run");
            Vec::new()
        }
    };
    for suspension in suspensions.iter() {
        if suspension.claimed_at.is_none()
            || suspension.cancelled_at.is_some()
            || !suspend::is_latest_for_node(suspension, &suspensions)
        {
            continue;
        }
        let Some(data) = suspension.resume_data.clone() else {
            continue;
        };
        let Some(index) = state.steps.iter().position(|step| {
            step.node_id == suspension.node_id && step.status == StepStatus::Running
        }) else {
            continue;
        };
        if !safe_to_repeat(inner, &state.run.run.definition, &suspension.node_id) {
            continue;
        }
        state.steps[index].status = StepStatus::Waiting;
        let step = &state.steps[index];
        jobs.push(PendingStart {
            node_id: suspension.node_id.clone(),
            seq: step.seq,
            input: step.input.clone(),
            attempts: step.attempts,
            started_at: step.started_at,
            mode: StartMode::Resume { data },
        });
    }
    if let Err(error) = inner.start_continuation_locked(state, jobs).await {
        tracing::warn!(run = %run_id, %error, "could not continue an interrupted run");
    }
}

/// Resumes the waits of waiting runs whose child runs have all ended.
async fn recover_waiting_children(inner: &Arc<crate::launcher::Inner>) -> Result<(), EngineError> {
    let mut after = None;
    loop {
        let filter = RunFilter {
            statuses: vec![RunStatus::Waiting],
            after,
            limit: RECOVERY_PAGE,
            ..RunFilter::default()
        };
        let page = inner
            .services
            .store
            .list_runs(&filter)
            .await
            .map_err(from_store)?;
        for summary in &page.runs {
            let run_id = summary.id;
            let _guard = inner.control.lock().await;
            if inner.is_active(run_id) {
                continue;
            }
            let Ok(Some(state)) = inner.services.store.load_run(run_id).await else {
                continue;
            };
            if state.run.status != RunStatus::Waiting {
                continue;
            }
            let jobs = subworkflow::ready_child_jobs(inner, &state).await;
            if jobs.is_empty() {
                continue;
            }
            if let Err(error) = inner.continue_or_push_locked(state, jobs).await {
                tracing::warn!(run = %run_id, %error, "could not continue a waiting run whose children ended");
            }
        }
        match page.next {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    Ok(())
}

/// Whether the step `node_id` of `definition` may run again after a crash.
fn safe_to_repeat(
    inner: &Arc<crate::launcher::Inner>,
    definition: &Workflow,
    node_id: &str,
) -> bool {
    let Some(spec) = definition.nodes.iter().find(|spec| spec.id == node_id) else {
        return false;
    };
    inner
        .services
        .registry
        .get(&spec.node_type, spec.type_version)
        .is_some_and(|node| node.descriptor().safe_to_repeat)
}

/// Marks a run failed during recovery.
async fn fail_recovered(
    inner: &Arc<crate::launcher::Inner>,
    run_id: ironpipe_core::RunId,
    error: RunError,
) {
    let _guard = inner.control.lock().await;
    let Ok(Some(state)) = inner.services.store.load_run(run_id).await else {
        return;
    };
    if state.run.status.is_terminal() {
        return;
    }
    let run = &state.run.run;
    let frame = Arc::new(RunFrame::new(
        Arc::clone(&inner.services),
        run_id,
        run.workflow_id,
        Arc::new(run.definition.clone()),
        inner.channel(run_id, true),
        None,
        run.parent.as_ref().map(|parent| parent.run_id),
    ));
    let output = suspend::last_output(&state.steps);
    inner
        .finish_run_locked(&frame, RunStatus::Failed, Some(error), output)
        .await;
}
