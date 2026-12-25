//! The `validate` command: checks a workflow file without running it.

use std::{fs, path::Path, process::ExitCode};

use ironpipe_core::{Issue, Workflow, validate};

use crate::{
    args::ValidateArgs,
    nodes,
    output::{self, EXIT_INVALID_WORKFLOW, EXIT_LOCAL_ERROR, EXIT_SUCCESS, ValidateOutput},
};

/// Reads and parses a workflow file. Any problem is a validation error with its path.
pub(crate) fn read_workflow(path: &Path) -> Result<Workflow, Issue> {
    let text = fs::read_to_string(path).map_err(|error| Issue {
        path: ".".into(),
        node_id: None,
        message: format!(
            "Could not read {}. Check the path and permissions: {error}",
            path.display()
        ),
    })?;
    Workflow::from_json(&text).map_err(|error| Issue {
        path: if error.path == "?" {
            ".".into()
        } else {
            error.path
        },
        node_id: None,
        message: error.message,
    })
}

/// Runs `ironpipe validate`.
pub(crate) fn run(args: ValidateArgs) -> ExitCode {
    let registry = nodes::registry();
    let file = args.file.display().to_string();
    let (workflow, errors, warnings) = match read_workflow(&args.file) {
        Ok(workflow) => {
            let report = validate(&workflow, &registry);
            (Some(workflow), report.errors, report.warnings)
        }
        Err(issue) => (None, vec![issue], Vec::new()),
    };
    let ok = errors.is_empty();
    let exit = if ok {
        EXIT_SUCCESS
    } else {
        EXIT_INVALID_WORKFLOW
    };

    if args.json {
        let document = ValidateOutput {
            format: output::JSON_FORMAT,
            ok,
            file,
            name: workflow.as_ref().map(|definition| definition.name.clone()),
            errors,
            warnings,
        };
        return write_json(&document, exit);
    }

    if ok {
        let name = workflow
            .as_ref()
            .map(|definition| definition.name.as_str())
            .unwrap_or("");
        let steps = workflow
            .as_ref()
            .map_or(0, |definition| definition.nodes.len());
        let plural = if steps == 1 { "" } else { "s" };
        if let Err(error) = output::write_stdout(&format!(
            "Valid workflow {name:?} ({steps} step{plural}).\n"
        )) {
            output::stderr_line(format!("error: could not write the result: {error}"));
            return ExitCode::from(EXIT_LOCAL_ERROR);
        }
    }
    for warning in &warnings {
        output::stderr_line(format!("warning: {}: {}", warning.path, warning.message));
    }
    for issue in &errors {
        if issue.path == "." || issue.path.is_empty() {
            output::stderr_line(format!("error: {}", issue.message));
        } else {
            output::stderr_line(format!("error: {}: {}", issue.path, issue.message));
        }
    }
    ExitCode::from(exit)
}

fn write_json(document: &ValidateOutput, exit: u8) -> ExitCode {
    match output::json_document(document) {
        Ok(text) => match output::write_stdout(&text) {
            Ok(()) => ExitCode::from(exit),
            Err(error) => {
                output::stderr_line(format!("error: could not write the result: {error}"));
                ExitCode::from(EXIT_LOCAL_ERROR)
            }
        },
        Err(message) => {
            output::stderr_line(format!("error: {message}"));
            ExitCode::from(EXIT_LOCAL_ERROR)
        }
    }
}
