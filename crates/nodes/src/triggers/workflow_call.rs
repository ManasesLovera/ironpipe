//! The `trigger.workflow_call` step.

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, PortMap,
    async_trait,
};
use serde_json::Value;

use super::{pass_through, trigger_descriptor};

struct WorkflowCallTrigger {
    descriptor: NodeDescriptor,
}

impl WorkflowCallTrigger {
    fn new() -> Self {
        Self {
            descriptor: trigger_descriptor(
                "trigger.workflow_call",
                "Workflow call",
                "Starts a workflow when another workflow calls it.",
                "workflow",
                Vec::new(),
            ),
        }
    }
}

#[async_trait]
impl Node for WorkflowCallTrigger {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![MAIN_PORT.to_owned()]
    }

    async fn execute(
        &self,
        _ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        Ok(pass_through(input))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(WorkflowCallTrigger::new());
}
