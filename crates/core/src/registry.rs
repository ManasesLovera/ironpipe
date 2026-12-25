use std::{collections::BTreeMap, fmt, sync::Arc};

use crate::{Node, NodeDescriptor};

/// Maps `(type, type_version)` to a step and lists step descriptors.
#[derive(Default, Clone)]
pub struct NodeRegistry {
    nodes: BTreeMap<String, BTreeMap<u32, Arc<dyn Node>>>,
}

impl NodeRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a step.
    ///
    /// # Panics
    ///
    /// Panics if the same type and version is already registered. Steps are registered
    /// once at startup from fixed code, so this is a programming error.
    pub fn register(&mut self, node: impl Node) {
        let descriptor = node.descriptor();
        let (node_type, version) = (descriptor.node_type, descriptor.version);
        let previous = self
            .nodes
            .entry(node_type.to_owned())
            .or_default()
            .insert(version, Arc::new(node));
        assert!(
            previous.is_none(),
            "step {node_type} version {version} is registered twice"
        );
    }

    /// The step for a type and version.
    #[must_use]
    pub fn get(&self, node_type: &str, version: u32) -> Option<Arc<dyn Node>> {
        self.nodes.get(node_type)?.get(&version).cloned()
    }

    /// All descriptors, ordered by type and then version.
    pub fn descriptors(&self) -> impl Iterator<Item = &NodeDescriptor> {
        self.nodes
            .values()
            .flat_map(BTreeMap::values)
            .map(|node| node.descriptor())
    }
}

impl fmt::Debug for NodeRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set()
            .entries(self.descriptors().map(|d| (d.node_type, d.version)))
            .finish()
    }
}
