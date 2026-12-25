use std::collections::BTreeMap;
use std::sync::Arc;

use axum::http::{Method, StatusCode};
use ironpipe_core::{
    Clock, CredentialId, RunId,
    store::{CredentialMeta, CredentialStore, Store, StoredCredential, VariableStore},
};
use ironpipe_server::SecretService;
use serde_json::{Value, json};

use crate::support::{TEST_KEY, TestApp};

async fn post_json(
    app: &TestApp,
    cookie: &str,
    path: &str,
    body: Value,
) -> crate::support::TestResponse {
    app.call(Method::POST, path)
        .session(cookie)
        .json(body)
        .send()
        .await
}

async fn preview(app: &TestApp, cookie: &str, body: Value) -> Value {
    let response = post_json(app, cookie, "/api/expressions/preview", body).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    response.json
}

#[tokio::test]
async fn expression_preview_resolves_against_run_data() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    app.store.set_variable("env", json!("prod")).await.unwrap();
    let workflow_id = app
        .seed_workflow(crate::support::set_workflow(
            "Preview",
            "hello {{ $json.message }}",
        ))
        .await;
    let started = post_json(
        &app,
        &cookie,
        &format!("/api/workflows/{workflow_id}/run"),
        json!({ "input": [
            { "json": { "message": "one" } },
            { "json": { "message": "two" } },
        ] }),
    )
    .await;
    assert_eq!(started.status, StatusCode::ACCEPTED, "{}", started.text);
    let run_id: RunId = started.json["run_id"].as_str().unwrap().parse().unwrap();
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, ironpipe_core::RunStatus::Success);

    // Without a run, the expression still resolves plain values and variables.
    let plain = preview(&app, &cookie, json!({ "expression": "{{ 1 + 1 }}" })).await;
    assert_eq!(plain, json!({ "ok": true, "value": 2 }));
    let mixed = preview(&app, &cookie, json!({ "expression": "n={{ 1 + 1 }}" })).await;
    assert_eq!(mixed, json!({ "ok": true, "value": "n=2" }));
    let variable = preview(&app, &cookie, json!({ "expression": "{{ $vars.env }}" })).await;
    assert_eq!(variable, json!({ "ok": true, "value": "prod" }));

    let base = json!({
        "run_id": run_id.to_string(),
        "node_id": "set",
        "item_index": 0,
    });
    let cases = [
        ("{{ $json.message }}", json!("one")),
        ("{{ $items[1].message }}", json!("two")),
        ("{{ $index }}", json!(0)),
        ("{{ $steps.start.json.message }}", json!("one")),
        ("{{ $steps.start.items[1].message }}", json!("two")),
        ("{{ $run.mode }}", json!("manual")),
        ("{{ $run.id }}", json!(run_id.to_string())),
        ("{{ $workflow.name }}", json!("Preview")),
        ("{{ $vars.env }}", json!("prod")),
    ];
    for (expression, expected) in cases {
        let mut body = base.clone();
        body["expression"] = json!(expression);
        let response = preview(&app, &cookie, body).await;
        assert_eq!(response["ok"], json!(true), "{expression}: {response}");
        assert_eq!(response["value"], expected, "{expression}");
    }
    let now = preview(
        &app,
        &cookie,
        json!({
            "expression": "{{ $now }}",
            "run_id": run_id.to_string(),
            "node_id": "set",
        }),
    )
    .await;
    assert!(now["value"].as_str().is_some_and(|text| text.contains('T')));

    let second_item = preview(
        &app,
        &cookie,
        json!({
            "expression": "{{ $json.message }}",
            "run_id": run_id.to_string(),
            "node_id": "set",
            "item_index": 1,
        }),
    )
    .await;
    assert_eq!(second_item["value"], json!("two"));

    // Without a node, the trigger input is used.
    let trigger = preview(
        &app,
        &cookie,
        json!({
            "expression": "{{ $json.message }}",
            "run_id": run_id.to_string(),
            "item_index": 1,
        }),
    )
    .await;
    assert_eq!(trigger["value"], json!("two"));

    // Expression errors are returned as data, not as an HTTP failure.
    let syntax = preview(&app, &cookie, json!({ "expression": "{{ ) }}" })).await;
    assert_eq!(syntax["ok"], json!(false));
    assert!(!syntax["message"].as_str().unwrap().is_empty());
    let runtime = preview(
        &app,
        &cookie,
        json!({ "expression": "{{ $json.missing.deeper }}" }),
    )
    .await;
    assert_eq!(runtime["ok"], json!(false));

    let unknown_node = post_json(
        &app,
        &cookie,
        "/api/expressions/preview",
        json!({
            "expression": "{{ 1 }}",
            "run_id": run_id.to_string(),
            "node_id": "nope",
        }),
    )
    .await;
    assert_eq!(unknown_node.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(unknown_node.error_code(), "validation_failed");
    assert_eq!(
        unknown_node.json["error"]["issues"][0]["path"],
        json!("node_id")
    );
    assert_eq!(
        unknown_node.json["error"]["message"],
        json!("The step nope is not in this run's workflow.")
    );
    assert_eq!(
        unknown_node.json["error"]["issues"][0]["message"],
        unknown_node.json["error"]["message"]
    );
    assert_eq!(
        unknown_node.json["error"]["issues"][0]["node_id"],
        json!("nope")
    );

    let missing_run = post_json(
        &app,
        &cookie,
        "/api/expressions/preview",
        json!({
            "expression": "{{ 1 }}",
            "run_id": RunId::new().to_string(),
        }),
    )
    .await;
    assert_eq!(missing_run.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn expression_preview_cannot_read_credentials() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let secret = "super-secret-value-123";
    app.store
        .set_variable("safevar", json!("visible"))
        .await
        .unwrap();

    // Store a real encrypted credential, so the server can decrypt it for runs.
    let secrets = SecretService::open(
        Arc::clone(&app.store) as Arc<dyn Store>,
        &app.dir,
        Some(TEST_KEY.to_owned()),
    )
    .await
    .unwrap();
    let credential_id = CredentialId::new();
    let blob = secrets
        .encrypt_fields(
            credential_id,
            &BTreeMap::from([("token".to_owned(), secret.to_owned())]),
        )
        .unwrap();
    let now = app.clock.now();
    app.store
        .create_credential(StoredCredential {
            meta: CredentialMeta {
                id: credential_id,
                name: "Payment API".to_owned(),
                credential_type: "bearer".to_owned(),
                created_at: now,
                updated_at: now,
            },
            blob,
        })
        .await
        .unwrap();

    for expression in [
        "{{ typeof $credentials }}",
        "{{ typeof $credential }}",
        "{{ typeof globalThis.$credentials }}",
        "{{ typeof $secrets }}",
    ] {
        let response = preview(&app, &cookie, json!({ "expression": expression })).await;
        assert_eq!(
            response,
            json!({ "ok": true, "value": "undefined" }),
            "{expression}"
        );
    }
    for expression in [
        "{{ $credentials }}",
        "{{ $credential('x') }}",
        "{{ globalThis.$credentials.token }}",
    ] {
        let response = post_json(
            &app,
            &cookie,
            "/api/expressions/preview",
            json!({ "expression": expression }),
        )
        .await;
        assert_eq!(response.status, StatusCode::OK, "{expression}");
        assert_eq!(response.json["ok"], json!(false), "{expression}");
        assert!(
            !response.text.contains(secret),
            "{expression} leaked the secret"
        );
        assert!(
            !response.text.contains("Payment API"),
            "{expression} leaked the credential name"
        );
    }
    let variable = preview(
        &app,
        &cookie,
        json!({ "expression": "{{ $vars.safevar }}" }),
    )
    .await;
    assert_eq!(variable, json!({ "ok": true, "value": "visible" }));
    assert!(!serde_json::to_string(&variable).unwrap().contains(secret));
}

#[tokio::test]
async fn curl_import_returns_http_step_params_and_safe_errors() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let response = post_json(
        &app,
        &cookie,
        "/api/import/curl",
        json!({
            "command": "curl -X POST https://example.com/api -H 'Content-Type: application/json' -d '{\"a\":1}'"
        }),
    )
    .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    let params = &response.json["params"];
    assert_eq!(params["method"], json!("POST"));
    assert_eq!(params["url"], json!("https://example.com/api"));
    assert_eq!(params["body_type"], json!("json"));
    assert_eq!(params["body_json"], json!({ "a": 1 }));
    assert!(params.as_object().is_some());

    let simple = post_json(
        &app,
        &cookie,
        "/api/import/curl",
        json!({ "command": "curl https://example.com/" }),
    )
    .await;
    assert_eq!(simple.status, StatusCode::OK);
    assert_eq!(simple.json["params"]["method"], json!("GET"));
    assert_eq!(simple.json["params"]["url"], json!("https://example.com/"));

    let no_url = post_json(
        &app,
        &cookie,
        "/api/import/curl",
        json!({ "command": "curl -X POST" }),
    )
    .await;
    assert_eq!(no_url.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(no_url.error_code(), "validation_failed");
    assert_eq!(no_url.json["error"]["issues"][0]["path"], json!("command"));
    assert_eq!(
        no_url.json["error"]["message"],
        no_url.json["error"]["issues"][0]["message"]
    );
    assert!(
        no_url.json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no URL")
    );

    let empty = post_json(&app, &cookie, "/api/import/curl", json!({})).await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(empty.json["error"]["issues"][0]["path"], json!("command"));
    assert_eq!(
        empty.json["error"]["message"],
        empty.json["error"]["issues"][0]["message"]
    );
    assert!(
        empty.json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("cURL command")
    );

    // Credentials are refused and never echoed back in the message.
    let secret = "secret-token-should-not-appear";
    let credential = post_json(
        &app,
        &cookie,
        "/api/import/curl",
        json!({ "command": format!("curl -H 'Authorization: Bearer {secret}' https://example.com") }),
    )
    .await;
    assert_eq!(credential.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(credential.error_code(), "validation_failed");
    assert_eq!(
        credential.json["error"]["message"],
        credential.json["error"]["issues"][0]["message"]
    );
    assert!(
        credential.json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("authentication header")
    );
    assert!(!credential.text.contains(secret));
}
