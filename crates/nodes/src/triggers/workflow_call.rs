//! The `trigger.workflow_call` step.

use std::sync::LazyLock;

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    PortMap, async_trait,
};
use serde_json::Value;

use super::pass_through;

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "trigger.workflow_call",
    version: 1,
    name: "Workflow call trigger",
    description: "Starts a workflow when another workflow calls it.",
    group: NodeGroup::Trigger,
    icon: "workflow",
    inputs: Vec::new(),
    params: Vec::new(),
    safe_to_repeat: true,
});

struct WorkflowCallTrigger;

#[async_trait]
impl Node for WorkflowCallTrigger {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![MAIN_PORT.to_owned()]
    }

    async fn execute(
        &self,
        _ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        pass_through(input)
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(WorkflowCallTrigger);
}
