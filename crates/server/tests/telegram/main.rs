//! Integration tests for the Telegram trigger service: polling, duplicates,
//! restarts, rate limits, wrong tokens, conflicts, and publish lifecycle.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;
mod tests;
