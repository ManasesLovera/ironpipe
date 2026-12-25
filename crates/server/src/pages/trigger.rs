//! Resolution of active public triggers to their published step parameters.

use ironpipe_core::{
    VersionId, Workflow, WorkflowId,
    store::{StoreError, TriggerFilter, TriggerKind},
};
use serde_json::Value;

use crate::state::AppState;

/// A published form or chat trigger matched by its public path.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedTrigger {
    /// The workflow that owns the trigger.
    pub(crate) workflow_id: WorkflowId,
    /// The published version the trigger belongs to.
    pub(crate) version_id: VersionId,
    /// The workflow name in the published definition.
    pub(crate) workflow_name: String,
    /// The published definition.
    pub(crate) definition: Workflow,
    /// The trigger step ID.
    pub(crate) node_id: String,
    /// The trigger step parameters.
    pub(crate) params: Value,
}

/// Finds the active trigger of `kind` at `path` and reads its published step.
///
/// Returns `None` when the path is not published, the version vanished, or the
/// step is not the expected trigger type.
pub(crate) async fn resolve(
    state: &AppState,
    kind: TriggerKind,
    path: &str,
    expected_node_type: &str,
) -> Result<Option<ResolvedTrigger>, StoreError> {
    let path = path.trim_matches('/');
    if path.is_empty() {
        return Ok(None);
    }
    let active = state
        .store()
        .find_active_triggers(&TriggerFilter {
            kind: Some(kind),
            method: None,
            path: Some(path.to_owned()),
            workflow_id: None,
        })
        .await?;
    let Some(active) = active.into_iter().next() else {
        return Ok(None);
    };
    let Some(version) = state.store().get_version(active.version_id).await? else {
        tracing::warn!(
            workflow = %active.workflow_id,
            version = %active.version_id,
            "the published version of an active trigger is missing"
        );
        return Ok(None);
    };
    let Some(node) = version.definition.node(&active.trigger.node_id) else {
        tracing::warn!(
            workflow = %active.workflow_id,
            node = %active.trigger.node_id,
            "an active trigger step is missing from its published version"
        );
        return Ok(None);
    };
    if node.node_type != expected_node_type {
        return Ok(None);
    }
    let params = node.params.clone();
    let workflow_name = version.definition.name.clone();
    Ok(Some(ResolvedTrigger {
        workflow_id: active.workflow_id,
        version_id: active.version_id,
        workflow_name,
        definition: version.definition,
        node_id: active.trigger.node_id,
        params,
    }))
}
