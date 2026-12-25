//! Private network blocking tests through real workflow runs and credential
//! checks.

use axum::http::{Method, StatusCode};
use ironpipe_server::ConfigOverrides;
use serde_json::{Value, json};

use crate::support::{LocalServer, TestApp, edge, http_params, node, workflow};

fn http_workflow(params: Value) -> Value {
    workflow(
        "HTTP",
        vec![
            node("start", "trigger.manual", json!({})),
            node("fetch", "action.http", params),
        ],
        vec![edge("start", "fetch")],
    )
}

#[tokio::test]
async fn block_private_networks_refuses_private_addresses_before_connecting() {
    let app = TestApp::memory_with(ConfigOverrides {
        block_private_networks: Some(true),
        ..ConfigOverrides::default()
    })
    .await;
    let cookie = app.setup().await;
    let server = LocalServer::counted().await;
    let port = url::Url::parse(&server.url).unwrap().port().unwrap();

    let draft = http_workflow(http_params(
        "{{ $json.url }}",
        json!({ "timeout_ms": 2000 }),
    ));
    let id = app.create_workflow(&cookie, draft).await;

    let urls = [
        format!("http://127.0.0.1:{port}/"),
        format!("http://localhost:{port}/"),
        format!("http://[::1]:{port}/"),
        format!("http://[::ffff:127.0.0.1]:{port}/"),
        "http://169.254.169.254/latest/meta-data/".to_owned(),
        "http://10.0.0.1/".to_owned(),
        "http://172.16.0.1/".to_owned(),
        "http://192.168.1.1/".to_owned(),
        "http://100.64.0.1/".to_owned(),
    ];
    for url in &urls {
        let run = app.run_draft(&cookie, &id, json!({ "url": url })).await;
        let detail = app.wait_terminal(&cookie, run).await;
        assert_eq!(detail["status"], json!("failed"), "{url}: {detail}");
        let text = detail.to_string();
        assert!(
            text.contains("private or reserved network") || text.contains("blocked_network"),
            "{url}: {text}"
        );
    }
    assert_eq!(
        server.hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "a blocked request reached the local server"
    );
}

#[tokio::test]
async fn private_network_blocking_applies_to_ai_credential_checks() {
    let app = TestApp::memory_with(ConfigOverrides {
        block_private_networks: Some(true),
        ..ConfigOverrides::default()
    })
    .await;
    let cookie = app.setup().await;
    let server = LocalServer::counted().await;
    let credential = app
        .create_credential(
            &cookie,
            "Local AI",
            "ai",
            json!({
                "base_url": format!("{}/v1", server.url),
                "api_key": "sk-local-sentinel-123456",
            }),
        )
        .await;

    let test = app
        .call(Method::POST, &format!("/api/credentials/{credential}/test"))
        .session(&cookie)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(test.status, StatusCode::OK, "{}", test.text);
    assert_eq!(test.json["ok"], json!(false), "{}", test.text);
    assert!(!test.text.contains("Connected"), "{}", test.text);

    let models = app
        .call(
            Method::GET,
            &format!("/api/credentials/{credential}/models"),
        )
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(
        models.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        models.text
    );
    assert_eq!(models.error_code(), "models_unavailable");
    assert_eq!(
        server.hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "credential checks must honor block_private_networks"
    );
}

#[tokio::test]
async fn local_requests_work_by_default_and_saved_data_stays_redacted() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let server = LocalServer::echo_auth().await;
    let secret = "local-bearer-sentinel-987654321";
    let credential = app
        .create_credential(
            &cookie,
            "Local bearer",
            "bearer",
            json!({ "token": secret }),
        )
        .await;
    let draft = http_workflow(http_params(
        &format!("{}/echo", server.url),
        json!({
            "auth_type": "bearer",
            "auth_bearer": credential,
            "timeout_ms": 3000,
        }),
    ));
    let id = app.create_workflow(&cookie, draft).await;
    let run = app.run_draft(&cookie, &id, json!({})).await;
    let detail = app.wait_terminal(&cookie, run).await;
    assert_eq!(detail["status"], json!("success"), "{detail}");
    assert_eq!(server.hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    let text = detail.to_string();
    assert!(!text.contains(secret), "saved run data leaked: {text}");
    let data = app
        .call(Method::GET, &format!("/api/runs/{run}/steps/fetch/data"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(data.status, StatusCode::OK, "{}", data.text);
    assert!(
        !data.text.contains(secret),
        "step data leaked: {}",
        data.text
    );
    assert!(data.text.contains("[redacted]"), "{}", data.text);
    assert!(
        data.text.contains("Bearer [redacted]"),
        "the request was sent but the echo was not redacted: {}",
        data.text
    );
}
