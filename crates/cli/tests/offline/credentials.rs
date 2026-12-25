//! Offline credentials, secret redaction, and run timeouts.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::tempdir;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use crate::support::{
    code, http_node, manual, output_async, parse_json, stderr_text, stdout_text, workflow,
    write_json, write_text,
};

fn http_workflow(url: String, auth_bearer: Option<&str>) -> Value {
    let mut params = json!({ "method": "GET", "url": url, "auth_type": "none" });
    if let Some(reference) = auth_bearer {
        params["auth_type"] = json!("bearer");
        params["auth_bearer"] = json!(reference);
    }
    workflow(
        "Call",
        vec![manual("start"), {
            let mut node = http_node("call", String::new());
            node["params"] = params;
            node
        }],
        vec![json!({ "from": "start", "to": "call" })],
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_credentials_authorize_and_secret_is_redacted() {
    const SECRET: &str = "s3cr3t-token-value";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "echo": SECRET,
            "ok": true
        })))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let definition = write_json(
        &dir,
        "call.json",
        &http_workflow(format!("{}/secret", server.uri()), Some("api")),
    );
    let credentials = write_json(
        &dir,
        "credentials.json",
        &json!({
            "api": { "type": "bearer", "fields": { "token": SECRET } }
        }),
    );
    let args = vec![
        "run".to_owned(),
        definition.to_string_lossy().into_owned(),
        "--json".to_owned(),
        "--credentials".to_owned(),
        credentials.to_string_lossy().into_owned(),
    ];
    let out = output_async(args, Vec::new()).await;
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let stdout = stdout_text(&out);
    let stderr = stderr_text(&out);
    assert!(
        !stdout.contains(SECRET),
        "stdout leaked the secret: {stdout}"
    );
    assert!(
        !stderr.contains(SECRET),
        "stderr leaked the secret: {stderr}"
    );
    let value = parse_json(&out);
    assert_eq!(value["run"]["status"], "success");
    assert_eq!(value["run"]["output"][0]["body"]["echo"], "[redacted]");
    assert_eq!(value["run"]["output"][0]["body"]["ok"], true);

    let requests = server.received_requests().await.expect("requests recorded");
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].headers.get("authorization").unwrap(),
        &format!("Bearer {SECRET}")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn environment_credentials_authorize_and_credentials_file_env_works() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/env"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let definition = write_json(
        &dir,
        "call.json",
        &http_workflow(format!("{}/env", server.uri()), Some("my-api")),
    );
    let args = vec![
        "run".to_owned(),
        definition.to_string_lossy().into_owned(),
        "--json".to_owned(),
    ];
    let out = output_async(
        args,
        vec![
            ("IRONPIPE_CREDENTIAL_MY_API_TYPE".into(), "bearer".into()),
            (
                "IRONPIPE_CREDENTIAL_MY_API_TOKEN".into(),
                "env-token-value".into(),
            ),
        ],
    )
    .await;
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    assert_eq!(parse_json(&out)["run"]["status"], "success");
    let requests = server.received_requests().await.expect("requests recorded");
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].headers.get("authorization").unwrap(),
        "Bearer env-token-value"
    );

    // The credentials file path can come from the environment.
    let credentials = write_json(
        &dir,
        "credentials.json",
        &json!({
            "my-api": { "type": "bearer", "fields": { "token": "file-env-token" } }
        }),
    );
    let out = output_async(
        vec![
            "run".to_owned(),
            definition.to_string_lossy().into_owned(),
            "--json".to_owned(),
        ],
        vec![(
            "IRONPIPE_CREDENTIALS_FILE".into(),
            credentials.to_string_lossy().into_owned(),
        )],
    )
    .await;
    assert_eq!(code(&out), 0, "{}", stderr_text(&out));
    let requests = server.received_requests().await.expect("requests recorded");
    let last = requests.last().unwrap();
    assert_eq!(
        last.headers.get("authorization").unwrap(),
        "Bearer file-env-token"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_credential_fails_the_run_cleanly() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/unused"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let dir = tempdir().unwrap();
    let definition = write_json(
        &dir,
        "call.json",
        &http_workflow(format!("{}/unused", server.uri()), Some("absent")),
    );
    let out = output_async(
        vec![
            "run".to_owned(),
            definition.to_string_lossy().into_owned(),
            "--json".to_owned(),
        ],
        Vec::new(),
    )
    .await;
    assert_eq!(code(&out), 1, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["run"]["status"], "failed");
    assert_eq!(value["run"]["error"]["code"], "credential_not_found");
    assert!(
        value["run"]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("absent")
    );
    assert!(
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty()
    );
}

#[test]
fn missing_credentials_file_is_a_local_error_exit_4() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("no-such-credentials.json");
    let example = crate::support::example("hello.json");
    let out = crate::support::run_args(&[
        "run",
        example.to_str().unwrap(),
        "--json",
        "--credentials",
        missing.to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 4, "{}", stderr_text(&out));
    let value = parse_json(&out);
    assert_eq!(value["status"], "error");
    assert_eq!(value["exit_code"], 4);
    assert_eq!(value["error"]["code"], "credentials_error");
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Could not read the credentials file")
    );

    let invalid = write_text(&dir, "bad-credentials.json", "{ nope");
    let out = crate::support::run_args(&[
        "run",
        example.to_str().unwrap(),
        "--credentials",
        invalid.to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 4);
    assert!(stderr_text(&out).contains("not valid"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timeout_override_stops_a_slow_run_with_exit_1() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/slow"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "ok": true }))
                .set_delay(Duration::from_secs(5)),
        )
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let mut definition = http_workflow(format!("{}/slow", server.uri()), None);
    definition["settings"] = json!({ "timeout_ms": 60_000 });
    let path = write_json(&dir, "slow.json", &definition);
    let started = Instant::now();
    let out = output_async(
        vec![
            "run".to_owned(),
            path.to_string_lossy().into_owned(),
            "--json".to_owned(),
            "--timeout".to_owned(),
            "200".to_owned(),
        ],
        Vec::new(),
    )
    .await;
    let elapsed = started.elapsed();
    assert_eq!(code(&out), 1, "{}", stderr_text(&out));
    assert!(
        elapsed < Duration::from_secs(3),
        "the run waited {elapsed:?} instead of the override"
    );
    let value = parse_json(&out);
    assert_eq!(value["status"], "failed");
    assert_eq!(value["run"]["status"], "failed");
    assert_eq!(value["run"]["error"]["code"], "run_timeout");
    assert!(
        value["run"]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("200 ms")
    );
}
