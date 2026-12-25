//! Fakes, builders, and the store conformance suite. Enabled by the `testkit` feature.
//!
//! This is test code: it panics on failures.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Only tests run this code.

mod builders;
mod clock;
pub mod conformance;
mod context;
mod script;
mod store;

pub use builders::{StubNode, WorkflowBuilder};
pub use clock::FakeClock;
pub use context::{ChildCall, FakeContext, FakeContextBuilder};
pub use script::FakeScriptEngine;
pub use store::MemoryStore;
