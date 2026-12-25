//! Types, traits, errors, the step registry, and the test kit. No I/O.

/// Maps `(type, type_version)` to a step and lists step descriptors.
///
/// Declared here so every step module can be wired to it before it exists.
#[derive(Debug, Default)]
pub struct NodeRegistry {}
