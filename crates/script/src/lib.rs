//! QuickJS expressions and scripts.

mod console;
mod convert;
mod engine;
mod error;
mod scope;
mod template;

pub use engine::{QuickJsConfig, QuickJsEngine};

/// Parses the `{{ }}` expressions of a template string without evaluating them.
///
/// Exposed for fuzz testing; returns the number of parsed parts, or `None` when
/// the template is invalid.
#[doc(hidden)]
#[must_use]
pub fn parse_template_for_fuzz(input: &str) -> Option<usize> {
    template::parse_template(input)
        .ok()
        .map(|parts| parts.len())
}
