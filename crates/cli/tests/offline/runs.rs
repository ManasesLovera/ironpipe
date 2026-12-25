//! Offline runs: results, progress, inputs, triggers, exit codes, and storage.

use std::fs;

use serde_json::{Value, json};
use tempfile::tempdir;

use crate::support::{
    assert_keys, code, example, manual, parse_json, run_args, run_in, stderr_text, stdout_text,
    workflow, write_json, write_text,
};

#[test]
fn hello_runs_offline_with_stable_json_shape() {
    let path = example("hello.json");
    let out = run_args(&[
        "run",
        path.to_str().unwrap(),
        "--input",
        r#"{"name":"Ada"}"#,
        "--json",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_keys(
        &value,
        &["format", "ok", "status", "exit_code", "run", "error"],
    );
    assert_eq!(value["format"], 1);
    assert_eq!(value["ok"], true);
    assert_eq!(value["status"], "success");
    assert_eq!(value["exit_code"], 0);
    assert_eq!(value["error"], Value::Null);

    let run = &value["run"];
    assert_keys(
        run,
        &["id", "status", "duration_ms", "output", "steps", "error"],
    );
    assert_eq!(run["status"], "success");
    assert!(run["id"].as_str().unwrap().len() > 10);
    assert!(run["duration_ms"].is_u64());
    assert_eq!(run["error"], Value::Null);
    assert_eq!(
        run["output"],
        json!([{ "name": "Ada", "greeting": "Hello, Ada!" }])
    );

    let steps = run["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    for step in steps {
        assert_keys(
            step,
            &[
                "node_id",
                "name",
                "type",
                "status",
                "attempts",
                "duration_ms",
                "item_counts",
                "error",
            ],
        );
        assert_eq!(step["status"], "success");
        assert_eq!(step["attempts"], 1);
        assert!(step["duration_ms"].is_u64());
        assert_eq!(step["item_counts"], json!({ "main": 1 }));
        assert_eq!(step["error"], Value::Null);
    }
    assert_eq!(steps[0]["node_id"], "start");
    assert_eq!(steps[0]["type"], "trigger.manual");
    assert_eq!(steps[0]["name"], "Manual trigger");
    assert_eq!(steps[1]["node_id"], "greet");
    assert_eq!(steps[1]["type"], "logic.set");
    assert_eq!(steps[1]["name"], "Add greeting");
}

#[test]
fn hello_runs_with_results_on_stdout_and_progress_on_stderr() {
    let path = example("hello.json");
    let out = run_args(&[
        "run",
        path.to_str().unwrap(),
        "--input",
        r#"{"name":"Ada"}"#,
    ]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let stdout = stdout_text(&out);
    let result: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(result, json!({ "name": "Ada", "greeting": "Hello, Ada!" }));
    let stderr = stderr_text(&out);
    assert!(stderr.contains("step start: success"), "{stderr}");
    assert!(stderr.contains("step greet: success"), "{stderr}");
    assert!(stderr.contains("main=1"), "{stderr}");
    assert!(stderr.contains(" ms"), "{stderr}");
    assert!(stderr.contains("Run "), "{stderr}");
    assert!(!stdout.contains("step greet"), "{stdout}");
}

#[test]
fn branching_runs_both_paths_offline() {
    let path = example("branching.json");
    let out = run_args(&[
        "run",
        path.to_str().unwrap(),
        "--input",
        r#"{"urgent":true,"summary":"Outage"}"#,
        "--json",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["run"]["status"], "success");
    assert_eq!(value["run"]["output"][0]["priority"], "high");
    assert_eq!(value["run"]["output"][0]["summary"], "Outage");
    let steps = value["run"]["steps"].as_array().unwrap();
    let find = |id: &str| steps.iter().find(|step| step["node_id"] == id).unwrap();
    assert_eq!(
        find("urgent")["item_counts"],
        json!({ "true": 1, "false": 0 })
    );
    assert_eq!(find("high")["status"], "success");
    assert_eq!(find("normal")["status"], "skipped");
    assert_eq!(find("normal")["attempts"], 0);
    assert_eq!(find("normal")["duration_ms"], Value::Null);
    assert_eq!(find("normal")["item_counts"], json!({}));

    let out = run_args(&[
        "run",
        path.to_str().unwrap(),
        "--input",
        r#"{"urgent":false,"summary":"Question"}"#,
        "--json",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["run"]["output"][0]["priority"], "normal");
    let steps = value["run"]["steps"].as_array().unwrap();
    let find = |id: &str| steps.iter().find(|step| step["node_id"] == id).unwrap();
    assert_eq!(find("high")["status"], "skipped");
    assert_eq!(find("normal")["status"], "success");

    // No input still succeeds and takes the false path.
    let out = run_args(&["run", path.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["run"]["output"][0]["priority"], "normal");
}

#[test]
fn input_accepts_arrays_and_at_files() {
    let path = example("hello.json");
    let out = run_args(&[
        "run",
        path.to_str().unwrap(),
        "--input",
        r#"[{"name":"Ada"},{"name":"Bob"}]"#,
        "--json",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    let output = value["run"]["output"].as_array().unwrap();
    assert_eq!(output.len(), 2);
    assert_eq!(output[0]["greeting"], "Hello, Ada!");
    assert_eq!(output[1]["greeting"], "Hello, Bob!");
    let steps = value["run"]["steps"].as_array().unwrap();
    let greet = steps
        .iter()
        .find(|step| step["node_id"] == "greet")
        .unwrap();
    assert_eq!(greet["item_counts"], json!({ "main": 2 }));

    let dir = tempdir().unwrap();
    let input_file = write_text(&dir, "input.json", r#"[{"name":"File"}]"#);
    let out = run_args(&[
        "run",
        path.to_str().unwrap(),
        "--input",
        &format!("@{}", input_file.display()),
        "--json",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["run"]["output"][0]["greeting"], "Hello, File!");

    // The default is one empty item.
    let out = run_args(&["run", path.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["run"]["output"].as_array().unwrap().len(), 1);
    assert!(
        value["run"]["output"][0]["greeting"]
            .as_str()
            .unwrap()
            .starts_with("Hello, ")
    );
}

#[test]
fn trigger_selection_is_single_and_explicit() {
    let dir = tempdir().unwrap();
    let path = write_json(
        &dir,
        "pick.json",
        &workflow(
            "Pick",
            vec![
                json!({ "id": "first", "type": "trigger.manual", "type_version": 1, "name": "First" }),
                json!({ "id": "second", "type": "trigger.manual", "type_version": 1, "name": "Second" }),
                json!({
                    "id": "a", "type": "logic.set", "type_version": 1, "name": "A",
                    "params": { "fields": [{ "path": "which", "type": "string", "value": "first" }] }
                }),
                json!({
                    "id": "b", "type": "logic.set", "type_version": 1, "name": "B",
                    "params": { "fields": [{ "path": "which", "type": "string", "value": "second" }] }
                }),
            ],
            vec![
                json!({ "from": "first", "to": "a" }),
                json!({ "from": "second", "to": "b" }),
            ],
        ),
    );
    let file = path.to_str().unwrap();

    let out = run_args(&["run", file, "--json"]);
    assert_eq!(code(&out), 2);
    let value = parse_json(&out);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "usage");
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("more than one manual trigger")
    );

    let out = run_args(&["run", file, "--trigger", "second", "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["run"]["output"][0]["which"], "second");
    let ids: Vec<&str> = value["run"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["node_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["second", "b"]);

    let out = run_args(&["run", file, "--trigger", "a", "--json"]);
    assert_eq!(code(&out), 2);
    assert!(
        parse_json(&out)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not a trigger")
    );

    let out = run_args(&["run", file, "--trigger", "missing"]);
    assert_eq!(code(&out), 2);
    assert!(stderr_text(&out).contains("no step with the ID"));
}

#[test]
fn failed_run_exits_1_with_error_in_run_report() {
    let dir = tempdir().unwrap();
    let path = write_json(
        &dir,
        "fail.json",
        &workflow(
            "Fails",
            vec![
                json!({ "id": "start", "type": "trigger.manual", "type_version": 1, "name": "Start" }),
                json!({
                    "id": "stop", "type": "logic.stop", "type_version": 1, "name": "Stop",
                    "params": { "message": "Boom", "code": "test_stopped" }
                }),
            ],
            vec![json!({ "from": "start", "to": "stop" })],
        ),
    );
    let file = path.to_str().unwrap();
    let out = run_args(&["run", file, "--json"]);
    assert_eq!(code(&out), 1, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_keys(
        &value,
        &["format", "ok", "status", "exit_code", "run", "error"],
    );
    assert_eq!(value["ok"], false);
    assert_eq!(value["status"], "failed");
    assert_eq!(value["exit_code"], 1);
    assert_eq!(value["error"], Value::Null);
    let run = &value["run"];
    assert_eq!(run["status"], "failed");
    assert_keys(&run["error"], &["code", "message", "node_id", "issues"]);
    assert_eq!(run["error"]["code"], "test_stopped");
    assert_eq!(run["error"]["message"], "Boom");
    assert_eq!(run["error"]["node_id"], "stop");
    assert_eq!(run["error"]["issues"], json!([]));
    let stop = run["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["node_id"] == "stop")
        .unwrap();
    assert_eq!(stop["status"], "failed");
    assert_eq!(stop["attempts"], 1);
    assert_eq!(stop["error"]["code"], "test_stopped");

    let out = run_args(&["run", file]);
    assert_eq!(code(&out), 1);
    assert_eq!(stdout_text(&out).trim(), "{}");
    assert!(stderr_text(&out).contains("error: test_stopped: Boom"));
}

#[test]
fn invalid_workflow_exits_3_with_json_and_human_errors() {
    let dir = tempdir().unwrap();
    let missing_trigger = write_json(
        &dir,
        "no-trigger.json",
        &json!({ "format": 1, "name": "Empty", "nodes": [], "edges": [] }),
    );
    let file = missing_trigger.to_str().unwrap();
    let out = run_args(&["run", file, "--json"]);
    assert_eq!(code(&out), 3, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_keys(
        &value,
        &["format", "ok", "status", "exit_code", "run", "error"],
    );
    assert_eq!(value["ok"], false);
    assert_eq!(value["status"], "invalid");
    assert_eq!(value["exit_code"], 3);
    assert_eq!(value["run"], Value::Null);
    assert_keys(&value["error"], &["code", "message", "node_id", "issues"]);
    assert_eq!(value["error"]["code"], "invalid_workflow");
    assert!(!value["error"]["issues"].as_array().unwrap().is_empty());

    let out = run_args(&["run", file]);
    assert_eq!(code(&out), 3);
    assert!(stdout_text(&out).is_empty());
    assert!(stderr_text(&out).contains("error:"));

    let malformed = write_text(&dir, "malformed.json", "{");
    let out = run_args(&["run", malformed.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 3);
    let value = parse_json(&out);
    assert_eq!(value["status"], "invalid");
    assert_eq!(value["error"]["issues"][0]["path"], ".");
}

#[test]
fn bad_input_and_unknown_arguments_exit_2_in_json() {
    let path = example("hello.json");
    let file = path.to_str().unwrap();
    for input in ["not json", "1", "[1]", "null"] {
        let out = run_args(&["run", file, "--input", input, "--json"]);
        assert_eq!(code(&out), 2, "{input}: {}", stderr_text(&out));
        let value = parse_json(&out);
        assert_eq!(value["ok"], false);
        assert_eq!(value["status"], "error");
        assert_eq!(value["exit_code"], 2);
        assert_eq!(value["run"], Value::Null);
        assert_eq!(value["error"]["code"], "usage");
        assert_keys(&value["error"], &["code", "message", "node_id", "issues"]);
        assert_eq!(value["error"]["issues"], json!([]));
    }
}

#[test]
fn workflows_that_need_the_server_or_a_wait_fail_clearly() {
    let dir = tempdir().unwrap();
    let cases = [
        (
            "wait",
            workflow(
                "Wait",
                vec![
                    json!({ "id": "start", "type": "trigger.manual", "type_version": 1, "name": "Start" }),
                    json!({ "id": "wait", "type": "logic.wait", "type_version": 1, "name": "Pause" }),
                ],
                vec![json!({ "from": "start", "to": "wait" })],
            ),
            "needs_wait",
            "waits",
        ),
        (
            "respond",
            workflow(
                "Respond",
                vec![
                    json!({ "id": "start", "type": "trigger.manual", "type_version": 1, "name": "Start" }),
                    json!({ "id": "reply", "type": "action.respond", "type_version": 1, "name": "Reply" }),
                ],
                vec![json!({ "from": "start", "to": "reply" })],
            ),
            "needs_server",
            "needs the server",
        ),
    ];
    for (name, definition, expected_code, expected_message) in cases {
        let path = write_json(&dir, &format!("{name}.json"), &definition);
        let out = run_args(&["run", path.to_str().unwrap(), "--json"]);
        assert_eq!(code(&out), 1, "{name}: {}", stderr_text(&out));
        let value = parse_json(&out);
        assert_eq!(value["ok"], false, "{name}");
        assert_eq!(value["status"], "failed", "{name}");
        assert_eq!(value["exit_code"], 1, "{name}");
        assert_eq!(value["run"], Value::Null, "{name}");
        assert_eq!(value["error"]["code"], expected_code, "{name}");
        assert!(
            value["error"]["message"]
                .as_str()
                .unwrap()
                .contains(expected_message),
            "{name}: {}",
            value["error"]["message"]
        );
        assert_eq!(
            value["error"]["node_id"],
            if name == "wait" { "wait" } else { "reply" }
        );

        let out = run_args(&["run", path.to_str().unwrap()]);
        assert_eq!(code(&out), 1, "{name}");
        assert!(
            stderr_text(&out).contains(expected_message),
            "{name}: {}",
            stderr_text(&out)
        );
    }

    let hook_only = write_json(
        &dir,
        "hook.json",
        &workflow(
            "Hooked",
            vec![json!({
                "id": "hook", "type": "trigger.webhook", "type_version": 1, "name": "Hook",
                "params": { "path": "hook" }
            })],
            vec![],
        ),
    );
    let out = run_args(&["run", hook_only.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 1, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["error"]["code"], "needs_server");
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no manual trigger")
    );

    let with_manual = write_json(
        &dir,
        "hook-and-manual.json",
        &workflow(
            "Both",
            vec![
                json!({ "id": "start", "type": "trigger.manual", "type_version": 1, "name": "Start" }),
                json!({
                    "id": "hook", "type": "trigger.webhook", "type_version": 1, "name": "Hook",
                    "params": { "path": "hook-two" }
                }),
            ],
            vec![],
        ),
    );
    let out = run_args(&[
        "run",
        with_manual.to_str().unwrap(),
        "--trigger",
        "hook",
        "--json",
    ]);
    assert_eq!(code(&out), 1, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["error"]["code"], "needs_server");
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Webhook trigger")
    );

    // The manual trigger in the same workflow still runs offline.
    let out = run_args(&["run", with_manual.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
}

#[test]
fn data_dir_persists_runs_and_in_memory_leaves_no_files() {
    let dir = tempdir().unwrap();
    let cwd = dir.path().join("cwd");
    fs::create_dir(&cwd).unwrap();
    let path = example("hello.json");
    let file = path.to_str().unwrap();

    let out = run_in(&cwd, &["run", file, "--input", r#"{"name":"Ada"}"#]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    assert_eq!(fs::read_dir(&cwd).unwrap().count(), 0);

    let data = dir.path().join("data");
    let data_arg = data.to_str().unwrap();
    let out = run_in(
        &cwd,
        &[
            "run",
            file,
            "--input",
            r#"{"name":"Ada"}"#,
            "--data-dir",
            data_arg,
        ],
    );
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let db = data.join("ironpipe.db");
    assert!(db.is_file(), "the database exists at {}", db.display());
    assert!(fs::metadata(&db).unwrap().len() > 0);
    assert_eq!(fs::read_dir(&cwd).unwrap().count(), 0);

    // A second run reuses the same database.
    let out = run_in(&cwd, &["run", file, "--data-dir", data_arg, "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    assert_eq!(parse_json(&out)["run"]["status"], "success");

    // A file where the directory should be is a local error.
    let blocker = dir.path().join("blocker");
    fs::write(&blocker, "not a directory").unwrap();
    let out = run_in(
        &cwd,
        &[
            "run",
            file,
            "--data-dir",
            blocker.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(code(&out), 4, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["status"], "error");
    assert_eq!(value["exit_code"], 4);
    assert_eq!(value["error"]["code"], "database_error");
}

#[test]
fn save_runs_none_still_reports_steps_from_events() {
    let dir = tempdir().unwrap();
    let definition = json!({
        "format": 1,
        "name": "Keep nothing",
        "settings": { "save_runs": "none" },
        "nodes": [
            { "id": "start", "type": "trigger.manual", "type_version": 1, "name": "Start" },
            {
                "id": "greet", "type": "logic.set", "type_version": 1, "name": "Greet",
                "params": { "fields": [{ "path": "ok", "type": "string", "value": "yes" }] }
            }
        ],
        "edges": [{ "from": "start", "to": "greet" }]
    });
    let path = write_json(&dir, "none.json", &definition);
    let out = run_args(&["run", path.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["run"]["status"], "success");
    assert_eq!(value["run"]["steps"].as_array().unwrap().len(), 2);
    assert_eq!(value["run"]["output"][0]["ok"], "yes");
}

#[test]
fn steps_expression_and_script_work_with_several_finished_steps() {
    let dir = tempdir().unwrap();
    let set = json!({
        "id": "a", "type": "logic.set", "type_version": 1, "name": "A",
        "params": { "fields": [{ "path": "x", "type": "string", "value": "one" }] }
    });
    let edges = vec![
        json!({ "from": "start", "to": "a" }),
        json!({ "from": "a", "to": "b" }),
    ];

    let expression = write_json(
        &dir,
        "steps-expression.json",
        &workflow(
            "Steps expression",
            vec![
                manual("start"),
                set.clone(),
                json!({
                    "id": "b", "type": "logic.set", "type_version": 1, "name": "B",
                    "params": { "fields": [{
                        "path": "seen", "type": "string",
                        "value": "{{ $steps.a.json.x }}"
                    }] }
                }),
            ],
            edges.clone(),
        ),
    );
    let out = run_args(&["run", expression.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["run"]["status"], "success");
    assert_eq!(value["run"]["output"][0]["seen"], "one");
    let steps = value["run"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    assert!(steps.iter().all(|step| step["status"] == "success"));

    let script = write_json(
        &dir,
        "steps-script.json",
        &workflow(
            "Steps script",
            vec![
                manual("start"),
                set,
                json!({
                    "id": "b", "type": "action.script", "type_version": 1, "name": "B",
                    "params": {
                        "mode": "all",
                        "code": "return { seen: $steps.a.json.x, keys: Object.keys($steps).sort() };"
                    }
                }),
            ],
            edges,
        ),
    );
    let out = run_args(&["run", script.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["run"]["status"], "success");
    assert_eq!(value["run"]["output"][0]["seen"], "one");
    assert_eq!(value["run"]["output"][0]["keys"], json!(["a", "start"]));
    assert_eq!(value["run"]["steps"].as_array().unwrap().len(), 3);
}
