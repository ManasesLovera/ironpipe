//! Runs published workflows for agent tools.

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use ironpipe_ai::agent::select_trigger;
use ironpipe_core::{
    AgentWorkflowError, AgentWorkflowRequest, AgentWorkflowRunner, Item, RunId, RunLauncher,
    RunMode, RunRequest, RunResult, RunStatus, store::Store,
};
use ironpipe_engine::Engine;

pub(crate) struct EngineWorkflowRunner {
    store: Arc<dyn Store>,
    engine: Arc<Engine>,
}

impl EngineWorkflowRunner {
    pub(crate) fn new(store: Arc<dyn Store>, engine: Arc<Engine>) -> Self {
        Self { store, engine }
    }
}

fn failure(message: impl Into<String>) -> AgentWorkflowError {
    AgentWorkflowError {
        message: message.into(),
    }
}

/// The model sees the step and the error code, never the message, which may quote data.
fn outcome(result: RunResult) -> Result<Vec<Item>, AgentWorkflowError> {
    match result.status {
        RunStatus::Success => Ok(result.output),
        RunStatus::Cancelled => Err(failure("The workflow was cancelled.")),
        _ => Err(failure(match result.error {
            Some(error) => match error.node_id {
                Some(node) => format!("The workflow failed at step {node} ({}).", error.error.code),
                None => format!("The workflow failed ({}).", error.error.code),
            },
            None => "The workflow failed.".to_owned(),
        })),
    }
}

#[async_trait]
impl AgentWorkflowRunner for EngineWorkflowRunner {
    async fn run_workflow(
        &self,
        request: AgentWorkflowRequest,
    ) -> Result<Vec<Item>, AgentWorkflowError> {
        let unreadable = |error| {
            tracing::error!(%error, "could not read an agent tool's workflow");
            failure("The workflow could not be read.")
        };
        let record = self
            .store
            .get_workflow(request.workflow_id)
            .await
            .map_err(unreadable)?
            .filter(|record| !record.archived)
            .ok_or_else(|| failure("The workflow was not found."))?;
        let unpublished = || failure("The workflow is not published.");
        let version_id = record.published_version_id.ok_or_else(unpublished)?;
        let definition = self
            .store
            .get_version(version_id)
            .await
            .map_err(unreadable)?
            .ok_or_else(unpublished)?
            .definition;
        let trigger_node = select_trigger(&definition, request.trigger_node.as_deref())
            .ok_or_else(|| failure("The workflow has no trigger to start from."))?
            .to_owned();

        let run_id = RunId::new();
        let run = RunRequest {
            run_id,
            workflow_id: request.workflow_id,
            version_id: Some(version_id),
            definition,
            trigger_node,
            mode: RunMode::Published,
            input: vec![Item::new(request.arguments)],
            target_node: None,
            reuse: BTreeMap::new(),
            parent: None,
            dedupe_key: None,
        };
        let engine = Arc::clone(&self.engine);
        let cancel = request.cancel;
        // The runtime drops this future on a timeout or a disconnect, so the run is
        // watched by a task that outlives it and cancels the run.
        let task = tokio::spawn(async move {
            let handle = engine.start(run).await.map_err(|error| {
                tracing::warn!(%error, "an agent tool could not start its workflow");
                failure("The workflow could not start.")
            })?;
            tokio::select! {
                result = handle.result => result
                    .map_err(|_| failure("The workflow did not finish."))
                    .and_then(outcome),
                () = cancel.cancelled() => {
                    if let Err(error) = engine.cancel(run_id).await {
                        tracing::debug!(%error, "the tool's run had already ended");
                    }
                    Err(failure("The workflow was cancelled."))
                }
            }
        });
        task.await
            .map_err(|_| failure("The workflow did not finish."))?
    }
}
