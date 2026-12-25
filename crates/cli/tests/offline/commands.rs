//! Help, command registration, validation, and node listing.

use serde_json::{Value, json};
use tempfile::tempdir;

use crate::support::{
    assert_keys, code, example, parse_json, run_args, stderr_text, stdout_text, write_json,
    write_text,
};

#[test]
fn help_lists_every_command_and_the_conventions() {
    let out = run_args(&["--help"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let text = stdout_text(&out);
    for word in [
        "run",
        "validate",
        "nodes",
        "serve",
        "reset-password",
        "backup",
        "restore",
        "doctor",
        "Exit codes",
        "130",
        "Offline credentials",
        "IRONPIPE_CREDENTIAL_",
        "IRONPIPE_CREDENTIALS_FILE",
    ] {
        assert!(text.contains(word), "help is missing {word:?}:\n{text}");
    }
}

#[test]
fn run_help_documents_flags_and_offline_rules() {
    let out = run_args(&["run", "--help"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let text = stdout_text(&out);
    for word in [
        "--input",
        "--trigger",
        "--json",
        "--timeout",
        "--data-dir",
        "--credentials",
        "in-memory",
        "ironpipe.db",
        "IRONPIPE_CREDENTIAL_",
        "never accepted as command arguments",
        "format",
        "exit_code",
    ] {
        assert!(
            text.to_lowercase().contains(&word.to_lowercase()),
            "run help is missing {word:?}:\n{text}"
        );
    }
}

#[test]
fn operation_commands_are_registered_and_have_help() {
    for name in ["backup", "restore", "doctor"] {
        let out = run_args(&[name, "--help"]);
        assert_eq!(code(&out), 0, "{name}: {}", stderr_text(&out));
        assert!(
            stdout_text(&out).contains("Usage:"),
            "{name}: {}",
            stdout_text(&out)
        );
    }
    // Missing required arguments are a usage error.
    for name in ["backup", "restore"] {
        let out = run_args(&[name]);
        assert_eq!(code(&out), 2, "{name}: {}", stderr_text(&out));
    }
}

#[test]
fn wrong_usage_exits_2() {
    for args in [
        vec!["run"],
        vec!["validate"],
        vec!["nodes", "extra"],
        vec!["not-a-command"],
        vec!["run", "examples/hello.json", "--nope"],
    ] {
        let out = run_args(&args);
        assert_eq!(code(&out), 2, "{args:?}: {}", stderr_text(&out));
    }
    let out = run_args(&["nodes", "--help"]);
    assert_eq!(code(&out), 0);
    assert!(stdout_text(&out).contains("--json"));
}

#[test]
fn all_examples_validate_with_json_and_human_output() {
    for (file, name) in [
        ("hello.json", "Hello"),
        ("branching.json", "Branching"),
        ("http.json", "HTTP Request"),
    ] {
        let path = example(file);
        let path = path.to_str().unwrap();
        let out = run_args(&["validate", path, "--json"]);
        assert_eq!(code(&out), 0, "{file}: {}", stderr_text(&out));
        let value = parse_json(&out);
        assert_keys(
            &value,
            &["format", "ok", "file", "name", "errors", "warnings"],
        );
        assert_eq!(value["format"], 1);
        assert_eq!(value["ok"], true);
        assert_eq!(value["name"], name);
        assert_eq!(value["errors"], json!([]));
        assert_eq!(value["warnings"], json!([]));
    }

    let path = example("hello.json");
    let out = run_args(&["validate", path.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    assert!(stdout_text(&out).contains("Valid workflow"));
    assert!(stdout_text(&out).contains("Hello"));
    assert!(stdout_text(&out).contains("2 steps"));
}

#[test]
fn validate_reports_validation_errors_with_json_and_exit_3() {
    let dir = tempdir().unwrap();
    let path = write_json(
        &dir,
        "duplicate.json",
        &json!({
            "format": 1,
            "name": "Broken",
            "nodes": [
                { "id": "start", "type": "trigger.manual", "type_version": 1, "name": "One" },
                { "id": "start", "type": "trigger.manual", "type_version": 1, "name": "Two" }
            ],
            "edges": []
        }),
    );
    let out = run_args(&["validate", path.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 3, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_keys(
        &value,
        &["format", "ok", "file", "name", "errors", "warnings"],
    );
    assert_eq!(value["ok"], false);
    assert_eq!(value["name"], "Broken");
    let errors = value["errors"].as_array().unwrap();
    assert!(!errors.is_empty());
    assert_keys(&errors[0], &["path", "node_id", "message"]);
    assert_eq!(errors[0]["path"], "nodes[1].id");
    assert_eq!(errors[0]["node_id"], "start");
    assert!(errors[0]["message"].as_str().unwrap().contains("twice"));

    let out = run_args(&["validate", path.to_str().unwrap()]);
    assert_eq!(code(&out), 3);
    assert!(stdout_text(&out).is_empty());
    assert!(stderr_text(&out).contains("nodes[1].id"));
    assert!(stderr_text(&out).contains("twice"));
}

#[test]
fn validate_reports_malformed_and_missing_files_with_exit_3() {
    let dir = tempdir().unwrap();
    let malformed = write_text(&dir, "bad.json", "{");
    let out = run_args(&["validate", malformed.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 3);
    let value: Value = parse_json(&out);
    assert_eq!(value["ok"], false);
    assert_eq!(value["name"], Value::Null);
    assert_keys(&value["errors"][0], &["path", "node_id", "message"]);
    assert_eq!(value["errors"][0]["path"], ".");

    let missing = dir.path().join("missing.json");
    let out = run_args(&["validate", missing.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 3);
    let value = parse_json(&out);
    assert_eq!(value["ok"], false);
    assert!(
        value["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("Could not read")
    );

    let out = run_args(&["validate", missing.to_str().unwrap()]);
    assert_eq!(code(&out), 3);
    assert!(stderr_text(&out).contains("Could not read"));
}

#[test]
fn nodes_lists_descriptors_json_and_human() {
    let out = run_args(&["nodes", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_keys(&value, &["format", "nodes"]);
    assert_eq!(value["format"], 1);
    let nodes = value["nodes"].as_array().unwrap();
    assert!(!nodes.is_empty());
    for node in nodes {
        assert_keys(
            node,
            &[
                "type",
                "version",
                "name",
                "description",
                "group",
                "icon",
                "inputs",
                "params",
                "safe_to_repeat",
            ],
        );
    }
    let manual = nodes
        .iter()
        .find(|node| node["type"] == "trigger.manual")
        .expect("manual trigger descriptor");
    assert_eq!(manual["safe_to_repeat"], true);
    assert_eq!(manual["group"], "trigger");
    assert_eq!(manual["inputs"], json!([]));
    let http = nodes
        .iter()
        .find(|node| node["type"] == "action.http")
        .expect("HTTP step descriptor");
    assert_eq!(http["safe_to_repeat"], false);
    assert!(
        nodes.iter().any(|node| node["type"] == "ai.generate"),
        "the AI step is registered"
    );
    assert!(
        nodes.iter().any(|node| node["type"] == "action.script"),
        "the script step is registered"
    );

    let out = run_args(&["nodes"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let text = stdout_text(&out);
    assert!(text.contains("trigger.manual@1"));
    assert!(text.contains("action.http@1"));
    assert!(text.contains("logic.set@1"));
}

#[cfg(unix)]
#[test]
fn unwritable_stderr_does_not_panic() {
    use std::fs::OpenOptions;
    use std::process::{Command, Stdio};

    let example = example("hello.json");
    let Ok(full) = OpenOptions::new().write(true).open("/dev/full") else {
        return;
    };
    let out = Command::new(crate::support::binary())
        .env_clear()
        .args(["run", example.to_str().unwrap(), "--json"])
        .stderr(Stdio::from(full))
        .output()
        .unwrap();
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    assert_eq!(parse_json(&out)["run"]["status"], "success");

    let dir = tempdir().unwrap();
    let bad = write_text(&dir, "bad.json", "{");
    let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
    let out = Command::new(crate::support::binary())
        .env_clear()
        .args(["run", bad.to_str().unwrap()])
        .stderr(Stdio::from(full))
        .output()
        .unwrap();
    assert_eq!(code(&out), 3);
}
