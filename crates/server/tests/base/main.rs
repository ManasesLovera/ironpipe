//! Integration tests for the server base: setup, authentication, security,
//! secrets, and graceful shutdown.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod auth;
mod secrets;
mod security;
mod server;
mod setup;
mod support;
