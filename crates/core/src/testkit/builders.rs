use async_trait::async_trait;
use serde_json::Value;

use crate::{
    Edge, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    NodeSpec, ParamField, PortMap, Workflow,
};

/// Builds workflows in tests. Nothing is validated.
#[derive(Debug, Clone)]
pub struct WorkflowBuilder {
    workflow: Workflow,
}

impl WorkflowBuilder {
    /// An empty workflow.
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            workflow: Workflow::new(name),
        }
    }

    /// Adds a step with default settings.
    #[must_use]
    pub fn node(self, id: &str, node_type: &str) -> Self {
        self.spec(NodeSpec::new(id, node_type))
    }

    /// Adds a configured step.
    #[must_use]
    pub fn spec(mut self, spec: NodeSpec) -> Self {
        self.workflow.nodes.push(spec);
        self
    }

    /// Connects `main` to `main`.
    #[must_use]
    pub fn edge(self, from: &str, to: &str) -> Self {
        self.connect(from, MAIN_PORT, to, MAIN_PORT)
    }

    /// Connects any output to any input.
    #[must_use]
    pub fn connect(mut self, from: &str, output: &str, to: &str, input: &str) -> Self {
        self.workflow.edges.push(Edge {
            from: from.into(),
            output: output.into(),
            to: to.into(),
            input: input.into(),
        });
        self
    }

    /// The workflow.
    #[must_use]
    pub fn build(self) -> Workflow {
        self.workflow
    }
}

/// A configurable step that passes all input items to its first output.
#[derive(Debug, Clone)]
pub struct StubNode {
    descriptor: NodeDescriptor,
    outputs: Vec<String>,
}

impl StubNode {
    /// A step with a `main` output and, unless it is a trigger, a `main` input.
    #[must_use]
    pub fn new(node_type: &'static str, group: NodeGroup) -> Self {
        Self {
            descriptor: NodeDescriptor {
                node_type,
                version: 1,
                name: node_type,
                description: "A test step.",
                group,
                icon: "box",
                inputs: if group == NodeGroup::Trigger {
                    Vec::new()
                } else {
                    vec![MAIN_PORT]
                },
                params: Vec::new(),
                safe_to_repeat: true,
            },
            outputs: vec![MAIN_PORT.into()],
        }
    }

    /// Replaces the outputs.
    #[must_use]
    pub fn with_outputs(mut self, outputs: &[&str]) -> Self {
        self.outputs = outputs.iter().map(|&o| o.to_owned()).collect();
        self
    }

    /// Replaces the inputs.
    #[must_use]
    pub fn with_inputs(mut self, inputs: Vec<&'static str>) -> Self {
        self.descriptor.inputs = inputs;
        self
    }

    /// Adds a parameter field.
    #[must_use]
    pub fn param(mut self, field: ParamField) -> Self {
        self.descriptor.params.push(field);
        self
    }
}

#[async_trait]
impl Node for StubNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        self.outputs.clone()
    }

    async fn execute(
        &self,
        _ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let mut output = PortMap::new();
        if let Some(first) = self.outputs.first() {
            output.insert(first.clone(), input.into_values().flatten().collect());
        }
        Ok(NodeOutcome::Output(output))
    }
}
