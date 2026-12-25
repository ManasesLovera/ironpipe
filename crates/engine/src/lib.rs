//! Graph execution, retries, suspend, and recovery.
//!
//! [`Engine`] implements `RunLauncher`. The embedder gives it a clock, the stores, a
//! script engine, the step registry, a credential resolver, and an HTTP client.
//!
//! - `graph` plans which steps take part in a run.
//! - `executor` runs the plan: joins, retries, timeouts, and the final status.
//! - `context` is what a step sees, and redacts secrets from everything it produces.
//! - `events` numbers and sends run events.
//! - `launcher` starts, queues, and cancels runs.
//! - `suspend`, `recovery`, and `subworkflow` are reserved for task 11.

mod context;
mod events;
mod executor;
mod graph;
mod launcher;
mod recovery;
mod subworkflow;
mod suspend;

pub use launcher::{Engine, EngineConfig, EngineDeps};
