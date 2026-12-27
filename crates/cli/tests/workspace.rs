//! Checks the dependency direction from `plan/ARCHITECTURE.md`.

use std::process::Command;

use serde_json::Value;

fn allowed(package: &str) -> &'static [&'static str] {
    match package {
        "ironpipe-core" => &[],
        "ironpipe-script" | "ironpipe-store" | "ironpipe-engine" | "ironpipe-nodes"
        | "ironpipe-ai" | "ironpipe-triggers" => &["ironpipe-core"],
        "ironpipe-knowledge" => &[],
        "ironpipe-server" => &[
            "ironpipe-core",
            "ironpipe-script",
            "ironpipe-store",
            "ironpipe-engine",
            "ironpipe-nodes",
            "ironpipe-ai",
            "ironpipe-triggers",
            "ironpipe-knowledge",
        ],
        "ironpipe-cli" => &[
            "ironpipe-server",
            "ironpipe-core",
            "ironpipe-script",
            "ironpipe-store",
            "ironpipe-engine",
            "ironpipe-nodes",
            "ironpipe-ai",
            "ironpipe-triggers",
            "ironpipe-knowledge",
        ],
        other => panic!("unknown crate {other}"),
    }
}

#[test]
fn crates_depend_only_downwards() {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages = metadata["packages"].as_array().unwrap();
    assert_eq!(packages.len(), 10);

    for package in packages {
        let name = package["name"].as_str().unwrap();
        for dependency in package["dependencies"].as_array().unwrap() {
            let target = dependency["name"].as_str().unwrap();
            // Test-only dependencies may cross the line.
            if dependency["kind"] == "dev" || !target.starts_with("ironpipe-") {
                continue;
            }
            assert!(
                allowed(name).contains(&target),
                "{name} must not depend on {target}"
            );
        }
    }
}
