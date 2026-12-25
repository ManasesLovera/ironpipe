//! Integration tests for schedule calculation, the preview API, and the scheduler
//! service.

#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]

mod dst;
mod fires;
mod flaky;
mod idle;
mod missed;
mod preview;
mod publish;
mod reload;
mod restart;
mod support;
