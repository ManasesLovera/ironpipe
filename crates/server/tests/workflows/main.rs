//! Integration tests for the workflow and version API.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[allow(dead_code)]
#[path = "../base/support.rs"]
mod support;

mod concurrency;
mod errors;
mod files;
mod helpers;
mod lifecycle;
mod list;
