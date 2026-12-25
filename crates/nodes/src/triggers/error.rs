//! The `trigger.error` step.

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, PortMap,
    async_trait,
};
use serde_json::Value;

use super::{pass_through, trigger_descriptor};

struct ErrorTrigger {
    descriptor: NodeDescriptor,
}

impl ErrorTrigger {
    fn new() -> Self {
        Self {
            descriptor: trigger_descriptor(
                "trigger.error",
                "Error trigger",
                "Starts a workflow when another published workflow fails.",
                "triangle-alert",
                Vec::new(),
            ),
        }
    }
}

#[async_trait]
impl Node for ErrorTrigger {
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
    registry.register(ErrorTrigger::new());
}
