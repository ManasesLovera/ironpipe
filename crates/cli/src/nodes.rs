//! The `nodes` command: lists the registered step types.

use std::process::ExitCode;

use ironpipe_core::{NodeGroup, NodeRegistry};

use crate::{
    args::NodesArgs,
    output::{self, EXIT_LOCAL_ERROR, EXIT_SUCCESS, NodesOutput},
};

/// The registry with every built-in step, as offline runs see it.
pub(crate) fn registry() -> NodeRegistry {
    let mut registry = NodeRegistry::new();
    ironpipe_nodes::register(&mut registry);
    ironpipe_ai::register(&mut registry);
    registry
}

fn group_label(group: NodeGroup) -> &'static str {
    match group {
        NodeGroup::Trigger => "trigger",
        NodeGroup::Logic => "logic",
        NodeGroup::Action => "action",
        NodeGroup::Ai => "ai",
    }
}

/// Runs `ironpipe nodes`.
pub(crate) fn run(args: NodesArgs) -> ExitCode {
    let registry = registry();
    if args.json {
        let document = NodesOutput {
            format: output::JSON_FORMAT,
            nodes: registry.descriptors().cloned().collect(),
        };
        let text = match output::json_document(&document) {
            Ok(text) => text,
            Err(message) => {
                output::stderr_line(format!("error: {message}"));
                return ExitCode::from(EXIT_LOCAL_ERROR);
            }
        };
        return match output::write_stdout(&text) {
            Ok(()) => ExitCode::from(EXIT_SUCCESS),
            Err(error) => {
                output::stderr_line(format!("error: could not write the result: {error}"));
                ExitCode::from(EXIT_LOCAL_ERROR)
            }
        };
    }

    let mut text = String::new();
    for descriptor in registry.descriptors() {
        use std::fmt::Write as _;
        let _ = writeln!(
            text,
            "{}@{}  {} [{}] - {}",
            descriptor.node_type,
            descriptor.version,
            descriptor.name,
            group_label(descriptor.group),
            descriptor.description
        );
    }
    match output::write_stdout(&text) {
        Ok(()) => ExitCode::from(EXIT_SUCCESS),
        Err(error) => {
            output::stderr_line(format!("error: could not write the result: {error}"));
            ExitCode::from(EXIT_LOCAL_ERROR)
        }
    }
}
