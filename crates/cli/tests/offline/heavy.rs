//! Reporting under bursts of step log events.

use serde_json::{Value, json};
use tempfile::tempdir;

use crate::support::{code, manual, parse_json, run_args, stderr_text, workflow, write_json};

fn heavy_workflow(save_runs: &str) -> Value {
    let code = r#"for (var i = 0; i < 1000; i++) { console.log("line " + i); } return $items;"#;
    let mut nodes = vec![manual("start")];
    let mut edges = Vec::new();
    for branch in 0..4 {
        let first = format!("b{branch}_first");
        let second = format!("b{branch}_second");
        nodes.push(json!({
            "id": first,
            "type": "action.script",
            "type_version": 1,
            "name": "Log once",
            "params": { "mode": "all", "code": code }
        }));
        nodes.push(json!({
            "id": second,
            "type": "action.script",
            "type_version": 1,
            "name": "Log twice",
            "params": { "mode": "all", "code": code }
        }));
        edges.push(json!({ "from": "start", "to": first }));
        edges.push(json!({ "from": first, "to": second }));
    }
    let mut definition = workflow("Heavy logs", nodes, edges);
    definition["settings"] = json!({ "save_runs": save_runs });
    definition
}

#[test]
fn heavy_logs_report_every_finished_step() {
    let dir = tempdir().unwrap();
    for save_runs in ["all", "none", "failed"] {
        let path = write_json(
            &dir,
            &format!("heavy-{save_runs}.json"),
            &heavy_workflow(save_runs),
        );
        let out = run_args(&["run", path.to_str().unwrap(), "--json"]);
        assert_eq!(code(&out), 0, "{save_runs}: {}", stderr_text(&out));
        let value = parse_json(&out);
        assert_eq!(value["run"]["status"], "success", "{save_runs}");
        let steps = value["run"]["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 9, "{save_runs}: {steps:?}");
        for step in steps {
            assert_eq!(step["status"], "success", "{save_runs}: {step}");
            assert_eq!(step["attempts"], 1, "{save_runs}: {step}");
            assert!(step["duration_ms"].is_u64(), "{save_runs}: {step}");
        }
        let ids: Vec<&str> = steps
            .iter()
            .map(|step| step["node_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids[0], "start");
        for branch in 0..4 {
            assert!(ids.contains(&format!("b{branch}_first").as_str()));
            assert!(ids.contains(&format!("b{branch}_second").as_str()));
        }
    }
}
