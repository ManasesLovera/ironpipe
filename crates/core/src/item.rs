use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A JSON object.
pub type JsonMap = serde_json::Map<String, serde_json::Value>;

/// Items by port name.
pub type PortMap = BTreeMap<String, Vec<Item>>;

/// The default input and output port.
pub const MAIN_PORT: &str = "main";

/// One unit of data passed between steps.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    /// The item's data, always an object.
    pub json: JsonMap,
}

impl Item {
    /// Wraps an object as an item.
    #[must_use]
    pub fn new(json: JsonMap) -> Self {
        Self { json }
    }
}
