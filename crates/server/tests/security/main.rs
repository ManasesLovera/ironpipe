//! Security review integration tests: authentication, origin checks,
//! injection, traversal, redirects, private networks, races, resource limits,
//! and secret handling, all through real requests.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod auth;
mod injection;
mod private_network;
mod races;
mod redirects;
mod resource;
mod secrets;
mod support;
mod traversal;
