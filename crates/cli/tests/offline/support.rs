//! Helpers shared by the offline command tests.

#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde_json::{Value, json};
use tempfile::TempDir;

/// The binary under test.
pub fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ironpipe"))
}

/// The repository root.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root exists")
}

/// An example workflow file.
pub fn example(name: &str) -> PathBuf {
    root().join("examples").join(name)
}

/// A command with a clean environment, so real secrets never leak into tests.
pub fn command() -> Command {
    let mut command = Command::new(binary());
    command.env_clear();
    command
}

/// Runs the binary with arguments and captures stdout and stderr.
pub fn run_args(args: &[&str]) -> Output {
    command().args(args).output().expect("the binary runs")
}

/// Runs the binary from a directory.
pub fn run_in(dir: &Path, args: &[&str]) -> Output {
    command()
        .current_dir(dir)
        .args(args)
        .output()
        .expect("the binary runs")
}

/// Runs the binary on a blocking thread while an async mock server is alive.
pub async fn output_async(args: Vec<String>, env: Vec<(String, String)>) -> Output {
    tokio::task::spawn_blocking(move || {
        let mut command = command();
        for (key, value) in env {
            command.env(key, value);
        }
        command.args(&args).output().expect("the binary runs")
    })
    .await
    .expect("the blocking task finishes")
}

pub fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn code(output: &Output) -> i32 {
    output.status.code().expect("the process exits normally")
}

pub fn parse_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("stdout is not JSON ({error}): {}", stdout_text(output)))
}

pub fn keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .expect("an object")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

pub fn assert_keys(value: &Value, expected: &[&str]) {
    let mut expected: Vec<String> = expected.iter().map(|key| (*key).to_owned()).collect();
    expected.sort();
    assert_eq!(keys(value), expected, "keys of {value}");
}

/// Writes a JSON file into a temporary directory and returns its path.
pub fn write_json(dir: &TempDir, name: &str, value: &Value) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, serde_json::to_string_pretty(value).unwrap()).expect("write fixture");
    path
}

/// Writes raw text into a temporary directory and returns its path.
pub fn write_text(dir: &TempDir, name: &str, text: &str) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, text).expect("write fixture");
    path
}

/// An action HTTP node whose URL is on a mock server.
pub fn http_node(id: &str, url: String) -> Value {
    json!({
        "id": id,
        "type": "action.http",
        "type_version": 1,
        "name": "Call an API",
        "params": { "method": "GET", "url": url, "auth_type": "none" }
    })
}

/// A manual start step.
pub fn manual(id: &str) -> Value {
    json!({
        "id": id,
        "type": "trigger.manual",
        "type_version": 1,
        "name": "Manual trigger"
    })
}

/// A workflow from nodes and edges.
pub fn workflow(name: &str, nodes: Vec<Value>, edges: Vec<Value>) -> Value {
    json!({ "format": 1, "name": name, "nodes": nodes, "edges": edges })
}
