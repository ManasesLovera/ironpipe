//! Integration tests for backup, restore, retention, doctor, logs, and metrics.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod backup_restore;
mod doctor;
mod monitoring;
mod retention;
mod support;
