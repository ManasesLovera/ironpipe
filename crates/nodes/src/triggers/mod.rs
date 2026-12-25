//! Trigger steps. They pass their start items through.

mod chat;
mod error;
mod form;
mod manual;
mod schedule;
mod telegram;
mod webhook;
mod workflow_call;

use ironpipe_core::NodeRegistry;

pub(crate) fn register(registry: &mut NodeRegistry) {
    chat::register(registry);
    error::register(registry);
    form::register(registry);
    manual::register(registry);
    schedule::register(registry);
    telegram::register(registry);
    webhook::register(registry);
    workflow_call::register(registry);
}
