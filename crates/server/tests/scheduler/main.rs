//! Integration tests for schedule calculation, the preview API, and the scheduler
//! service.

#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]

mod dst;
mod fires;
mod idle;
mod missed;
mod preview;
mod publish;
mod restart;
mod support;
