//! Built-in steps, one file each. The AI step lives in `ironpipe-ai`.

mod conditions;
mod triggers;
mod logic {
    pub(crate) mod approval;
    pub(crate) mod filter;
    pub(crate) mod if_;
    pub(crate) mod merge;
    pub(crate) mod set;
    pub(crate) mod stop;
    pub(crate) mod switch;
    pub(crate) mod wait;
}
mod action {
    pub(crate) mod http;
    pub(crate) mod respond;
    pub(crate) mod run_workflow;
    pub(crate) mod script;
    pub(crate) mod telegram;
}

use ironpipe_core::NodeRegistry;

pub use action::http::{CurlImportError, build_client, import_curl};
pub use triggers::random_trigger_path;

/// Adds every built-in step to the registry.
pub fn register(registry: &mut NodeRegistry) {
    triggers::register(registry);
    logic::approval::register(registry);
    logic::filter::register(registry);
    logic::if_::register(registry);
    logic::merge::register(registry);
    logic::set::register(registry);
    logic::stop::register(registry);
    logic::switch::register(registry);
    logic::wait::register(registry);
    action::http::register(registry);
    action::respond::register(registry);
    action::run_workflow::register(registry);
    action::script::register(registry);
    action::telegram::register(registry);
}
