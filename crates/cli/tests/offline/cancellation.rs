//! Clean cancellation with Ctrl+C.

use std::{
    io::Read,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tempfile::tempdir;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use crate::support::{binary, http_node, manual, workflow, write_json};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ctrl_c_cancels_a_running_workflow_with_exit_130() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/hang"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(10)))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let path = write_json(
        &dir,
        "hang.json",
        &workflow(
            "Hang",
            vec![
                manual("start"),
                http_node("call", format!("{}/hang", server.uri())),
            ],
            vec![json!({ "from": "start", "to": "call" })],
        ),
    );

    let mut child = Command::new(binary())
        .env_clear()
        .args(["run", path.to_str().unwrap(), "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary starts");

    // Wait until the run is inside the HTTP request, so the signal handler is installed.
    let mut sent = false;
    for _ in 0..100 {
        if server
            .received_requests()
            .await
            .is_some_and(|requests| !requests.is_empty())
        {
            sent = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !sent {
        let _ = child.kill();
        let output = child.wait_with_output().expect("the child exits");
        panic!(
            "the HTTP step never reached the mock server; stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let kill = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill runs");
    assert!(kill.success(), "kill -INT failed");

    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().expect("the child status") {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("the run did not stop after Ctrl+C");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    let mut stdout = String::new();
    let mut stderr = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut stdout)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();

    assert_eq!(status.code(), Some(130), "stderr: {stderr}");
    let value: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|error| panic!("stdout is not JSON ({error}): {stdout}"));
    assert_eq!(value["format"], 1);
    assert_eq!(value["ok"], false);
    assert_eq!(value["status"], "cancelled");
    assert_eq!(value["exit_code"], 130);
    assert_eq!(value["run"]["status"], "cancelled");
    assert_eq!(value["error"], Value::Null);
}
