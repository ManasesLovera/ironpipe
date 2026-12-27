use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{Method, StatusCode};
use ironpipe_core::{
    Clock, NodeSpec, OnError, Position, Retry, VersionId, Workflow, WorkflowId,
    store::{CredentialStore, Publish, WorkflowStore},
};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

use crate::support::{TestApp, TestResponse};

const SECRET_TOKEN: &str = "tok-super-secret-0123456789";
const API_KEY: &str = "sk-live-super-secret-9876543210";
const NEW_API_KEY: &str = "sk-live-replacement-secret-123456";
const BOT_TOKEN: &str = "123456:telegram-secret-token";

fn node(id: &str, node_type: &str, params: Value) -> NodeSpec {
    NodeSpec {
        id: id.to_owned(),
        node_type: node_type.to_owned(),
        type_version: 1,
        name: id.to_owned(),
        position: Position::default(),
        params,
        disabled: false,
        notes: String::new(),
        on_error: OnError::default(),
        always_output: false,
        retry: Retry::default(),
        timeout_ms: 60_000,
        mock_output: None,
    }
}

async fn seed_workflow(app: &TestApp, name: &str, nodes: Vec<NodeSpec>) -> WorkflowId {
    let id = WorkflowId::new();
    let mut workflow = Workflow::new(name);
    workflow.nodes = nodes;
    app.store
        .create_workflow(id, workflow, app.clock.now())
        .await
        .unwrap();
    id
}

async fn create_credential(app: &TestApp, cookie: &str, body: Value) -> TestResponse {
    app.call(Method::POST, "/api/credentials")
        .session(cookie)
        .json(body)
        .send()
        .await
}

async fn update_credential(app: &TestApp, cookie: &str, id: &str, body: Value) -> TestResponse {
    app.call(Method::PUT, &format!("/api/credentials/{id}"))
        .session(cookie)
        .json(body)
        .send()
        .await
}

async fn get_credential(app: &TestApp, cookie: &str, id: &str) -> TestResponse {
    app.call(Method::GET, &format!("/api/credentials/{id}"))
        .cookie(cookie)
        .send()
        .await
}

async fn delete_credential(app: &TestApp, cookie: &str, id: &str, query: &str) -> TestResponse {
    app.call(Method::DELETE, &format!("/api/credentials/{id}{query}"))
        .session(cookie)
        .send()
        .await
}

async fn test_credential(app: &TestApp, cookie: &str, id: &str) -> TestResponse {
    app.call(Method::POST, &format!("/api/credentials/{id}/test"))
        .session(cookie)
        .send()
        .await
}

async fn credential_models(app: &TestApp, cookie: &str, id: &str) -> TestResponse {
    app.call(Method::GET, &format!("/api/credentials/{id}/models"))
        .cookie(cookie)
        .send()
        .await
}

#[tokio::test]
async fn credential_types_list_every_type_with_form_fields() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let response = app
        .call(Method::GET, "/api/credential-types")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    let types = response.json.as_array().unwrap();
    let summary: Vec<(&str, &str, bool)> = types
        .iter()
        .map(|ty| {
            (
                ty["type"].as_str().unwrap(),
                ty["name"].as_str().unwrap(),
                ty["testable"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("basic", "Basic sign-in", false),
            ("bearer", "Bearer token", false),
            ("header", "Header", false),
            ("ai", "AI provider", true),
            ("telegram", "Telegram bot", true),
            ("exa", "Exa web search", false),
            ("whatsapp_cloud", "WhatsApp Cloud API", false),
            ("instagram", "Instagram Messaging", false),
        ]
    );
    for ty in types {
        let fields = ty["fields"].as_array().unwrap();
        assert!(!fields.is_empty(), "{ty}");
        for field in fields {
            let object = field.as_object().unwrap();
            for key in ["key", "label", "secret", "required", "help"] {
                assert!(object.contains_key(key), "{ty}: {field}");
            }
            assert_eq!(object.len(), 5, "{field}");
            assert!(field["secret"].is_boolean(), "{field}");
            assert!(field["required"].is_boolean(), "{field}");
            assert!(field["key"].is_string(), "{field}");
            assert!(field["label"].is_string(), "{field}");
        }
    }
    let field_keys = |name: &str| -> Vec<String> {
        types.iter().find(|ty| ty["type"] == name).unwrap()["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["key"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(field_keys("basic"), vec!["username", "password"]);
    assert_eq!(field_keys("bearer"), vec!["token"]);
    assert_eq!(field_keys("header"), vec!["name", "value"]);
    assert_eq!(field_keys("ai"), vec!["base_url", "api_key"]);
    assert_eq!(field_keys("telegram"), vec!["token"]);

    let ai = types.iter().find(|ty| ty["type"] == "ai").unwrap();
    let fields = ai["fields"].as_array().unwrap();
    assert_eq!(fields[0]["required"], json!(true));
    assert_eq!(fields[1]["required"], json!(false));
    assert_eq!(fields[1]["secret"], json!(true));
    let basic = types.iter().find(|ty| ty["type"] == "basic").unwrap();
    assert_eq!(basic["fields"][0]["secret"], json!(false));
    assert_eq!(basic["fields"][1]["secret"], json!(true));
}

#[tokio::test]
async fn credentials_crud_returns_metadata_and_never_values() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let created = create_credential(
        &app,
        &cookie,
        json!({ "name": "CI token", "type": "bearer", "data": { "token": SECRET_TOKEN } }),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    created.assert_no_secrets(&[SECRET_TOKEN], "create");
    let id = created.json["id"].as_str().unwrap().to_owned();
    assert_eq!(created.json["name"], json!("CI token"));
    assert_eq!(created.json["type"], json!("bearer"));
    assert_eq!(created.json["fields_set"], json!(["token"]));
    assert_eq!(created.json["used_by"], json!([]));
    assert!(created.json.get("data").is_none());
    assert!(created.json["created_at"].is_string());
    assert!(created.json["updated_at"].is_string());

    app.clock.advance(Duration::from_secs(5));
    let renamed = update_credential(
        &app,
        &cookie,
        &id,
        json!({ "name": "Renamed", "type": "bearer", "data": {} }),
    )
    .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text);
    renamed.assert_no_secrets(&[SECRET_TOKEN], "rename");
    assert_eq!(renamed.json["name"], json!("Renamed"));
    assert_eq!(renamed.json["fields_set"], json!(["token"]));
    assert_eq!(renamed.json["created_at"], created.json["created_at"]);
    assert_ne!(renamed.json["updated_at"], created.json["updated_at"]);

    let one = get_credential(&app, &cookie, &id).await;
    assert_eq!(one.status, StatusCode::OK, "{}", one.text);
    one.assert_no_secrets(&[SECRET_TOKEN], "read");
    assert_eq!(one.json["id"], json!(id));

    let listed = app
        .call(Method::GET, "/api/credentials")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(listed.status, StatusCode::OK);
    listed.assert_no_secrets(&[SECRET_TOKEN], "list");
    let rows = listed.json.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], json!(id));

    let deleted = delete_credential(&app, &cookie, &id, "").await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.text);
    let gone = get_credential(&app, &cookie, &id).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    gone.assert_no_secrets(&[SECRET_TOKEN], "missing read");

    // A malformed or unknown ID is a 404, not a 500.
    for bad in ["not-an-id", "00000000-0000-7000-8000-000000000000"] {
        let response = get_credential(&app, &cookie, bad).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{bad}");
        assert_eq!(response.error_code(), "not_found", "{bad}");
    }
}

#[tokio::test]
async fn updating_omitted_fields_keeps_old_values_and_empty_clears_optional_ones() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let server = MockServer::start().await;
    let base_url = format!("{}/v1", server.uri());
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", format!("Bearer {API_KEY}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": "llama3.2" }] })),
        )
        .mount(&server)
        .await;

    let created = create_credential(
        &app,
        &cookie,
        json!({
            "name": "Local",
            "type": "ai",
            "data": { "base_url": base_url, "api_key": API_KEY },
        }),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    assert_eq!(created.json["fields_set"], json!(["api_key", "base_url"]));
    let id = created.json["id"].as_str().unwrap().to_owned();

    // Rename with no data: both old values stay, which the mock server proves by
    // requiring the old key on the connection test.
    let renamed = update_credential(
        &app,
        &cookie,
        &id,
        json!({ "name": "Renamed", "type": "ai", "data": {} }),
    )
    .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text);
    assert_eq!(renamed.json["fields_set"], json!(["api_key", "base_url"]));
    let tested = test_credential(&app, &cookie, &id).await;
    assert_eq!(tested.status, StatusCode::OK, "{}", tested.text);
    assert_eq!(tested.json["ok"], json!(true), "{}", tested.text);
    tested.assert_no_secrets(&[API_KEY], "test after rename");
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0]
            .headers
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("Bearer {API_KEY}")
    );

    // Replace the key only: the base URL stays and the new key is used.
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", format!("Bearer {NEW_API_KEY}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": "qwen2.5" }] })),
        )
        .mount(&server)
        .await;
    let replaced = update_credential(
        &app,
        &cookie,
        &id,
        json!({ "name": "Renamed", "type": "ai", "data": { "api_key": NEW_API_KEY } }),
    )
    .await;
    assert_eq!(replaced.status, StatusCode::OK, "{}", replaced.text);
    replaced.assert_no_secrets(&[API_KEY, NEW_API_KEY], "replace");
    assert_eq!(replaced.json["fields_set"], json!(["api_key", "base_url"]));
    let tested = test_credential(&app, &cookie, &id).await;
    assert_eq!(tested.json["ok"], json!(true), "{}", tested.text);
    tested.assert_no_secrets(&[API_KEY, NEW_API_KEY], "test after replace");
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1]
            .headers
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("Bearer {NEW_API_KEY}")
    );

    // An empty optional field clears it; a new base URL takes effect.
    let second = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": "llama3.2" }] })),
        )
        .mount(&second)
        .await;
    let cleared = update_credential(
        &app,
        &cookie,
        &id,
        json!({
            "name": "Renamed",
            "type": "ai",
            "data": { "base_url": format!("{}/v1", second.uri()), "api_key": "" },
        }),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.text);
    assert_eq!(cleared.json["fields_set"], json!(["base_url"]));
    let tested = test_credential(&app, &cookie, &id).await;
    assert_eq!(tested.json["ok"], json!(true), "{}", tested.text);
    tested.assert_no_secrets(&[API_KEY, NEW_API_KEY], "test after clearing key");
    let requests = second.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        !requests[0].headers.contains_key("authorization"),
        "a cleared API key must not be sent"
    );
}

#[tokio::test]
async fn creating_and_updating_validate_input() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let cases: Vec<(Value, &str)> = vec![
        (
            json!({ "name": "x", "type": "unknown", "data": {} }),
            "type",
        ),
        (
            json!({ "name": "", "type": "bearer", "data": { "token": SECRET_TOKEN } }),
            "name",
        ),
        (
            json!({ "name": "   ", "type": "bearer", "data": { "token": SECRET_TOKEN } }),
            "name",
        ),
        (
            json!({ "name": "x", "type": "bearer", "data": {} }),
            "data.token",
        ),
        (
            json!({ "name": "x", "type": "bearer", "data": { "token": "" } }),
            "data.token",
        ),
        (
            json!({ "name": "x", "type": "bearer", "data": { "token": SECRET_TOKEN, "extra": "y" } }),
            "data.extra",
        ),
        (
            json!({ "name": "x", "type": "basic", "data": { "username": "alice" } }),
            "data.password",
        ),
        (
            json!({ "name": "x", "type": "basic", "data": { "password": SECRET_TOKEN } }),
            "data.username",
        ),
        (
            json!({ "name": "x", "type": "header", "data": { "value": SECRET_TOKEN } }),
            "data.name",
        ),
        (
            json!({ "name": "x", "type": "ai", "data": {} }),
            "data.base_url",
        ),
        (
            json!({ "name": "x", "type": "telegram", "data": {} }),
            "data.token",
        ),
    ];
    for (body, path) in cases {
        let response = create_credential(&app, &cookie, body).await;
        assert_eq!(
            response.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{path}: {}",
            response.text
        );
        assert_eq!(response.error_code(), "validation_failed", "{path}");
        assert!(
            response.issue_paths().iter().any(|p| p == path),
            "{path}: {}",
            response.text
        );
        response.assert_no_secrets(&[SECRET_TOKEN], "invalid create");
    }
    // Nothing was created by the rejected requests.
    let listed = app
        .call(Method::GET, "/api/credentials")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(listed.json, json!([]));

    // Optional AI key may be absent.
    let without_key = create_credential(
        &app,
        &cookie,
        json!({ "name": "Local", "type": "ai", "data": { "base_url": "http://localhost:11434/v1" } }),
    )
    .await;
    assert_eq!(
        without_key.status,
        StatusCode::CREATED,
        "{}",
        without_key.text
    );
    assert_eq!(without_key.json["fields_set"], json!(["base_url"]));
    let id = without_key.json["id"].as_str().unwrap().to_owned();

    // The type cannot change.
    let wrong_type = update_credential(
        &app,
        &cookie,
        &id,
        json!({ "name": "Local", "type": "bearer", "data": { "token": SECRET_TOKEN } }),
    )
    .await;
    assert_eq!(wrong_type.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(wrong_type.issue_paths().iter().any(|p| p == "type"));
    wrong_type.assert_no_secrets(&[SECRET_TOKEN], "type change");

    // Unknown fields are rejected.
    let unknown = update_credential(
        &app,
        &cookie,
        &id,
        json!({ "name": "Local", "type": "ai", "data": { "extra": "value" } }),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(unknown.issue_paths().iter().any(|p| p == "data.extra"));

    // Required fields cannot be cleared.
    let required = create_credential(
        &app,
        &cookie,
        json!({ "name": "Bot", "type": "telegram", "data": { "token": BOT_TOKEN } }),
    )
    .await;
    assert_eq!(required.status, StatusCode::CREATED, "{}", required.text);
    let bot_id = required.json["id"].as_str().unwrap().to_owned();
    let cleared = update_credential(
        &app,
        &cookie,
        &bot_id,
        json!({ "name": "Bot", "type": "telegram", "data": { "token": "" } }),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(cleared.issue_paths().iter().any(|p| p == "data.token"));
    cleared.assert_no_secrets(&[BOT_TOKEN], "required clear");
    let after = get_credential(&app, &cookie, &bot_id).await;
    assert_eq!(after.json["fields_set"], json!(["token"]));

    // A missing type on update keeps the stored type.
    let renamed = update_credential(
        &app,
        &cookie,
        &bot_id,
        json!({ "name": "Renamed bot", "data": {} }),
    )
    .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text);
    assert_eq!(renamed.json["type"], json!("telegram"));

    // The type is required on create.
    let no_type = create_credential(&app, &cookie, json!({ "name": "x", "data": {} })).await;
    assert_eq!(no_type.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(no_type.issue_paths().iter().any(|p| p == "type"));
}

#[tokio::test]
async fn deleting_a_credential_in_use_requires_confirmation() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let created = create_credential(
        &app,
        &cookie,
        json!({ "name": "Support API", "type": "bearer", "data": { "token": SECRET_TOKEN } }),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    let id = created.json["id"].as_str().unwrap().to_owned();

    let first = seed_workflow(
        &app,
        "Support chatbot",
        vec![node(
            "fetch",
            "action.http",
            json!({ "method": "GET", "url": "https://example.test", "auth_type": "bearer", "auth_bearer": id }),
        )],
    )
    .await;
    let second = seed_workflow(
        &app,
        "Sales report",
        vec![node(
            "fetch",
            "action.http",
            json!({ "method": "GET", "url": "https://example.test", "auth_type": "bearer", "auth_bearer": id }),
        )],
    )
    .await;

    let one = get_credential(&app, &cookie, &id).await;
    assert_eq!(one.status, StatusCode::OK);
    let used_by = one.json["used_by"].as_array().unwrap();
    assert_eq!(used_by.len(), 2);
    assert!(
        used_by
            .iter()
            .any(|use_| use_["id"] == first.to_string() && use_["name"] == "Support chatbot"),
        "{used_by:?}"
    );
    assert!(
        used_by
            .iter()
            .any(|use_| use_["id"] == second.to_string() && use_["name"] == "Sales report"),
        "{used_by:?}"
    );
    let listed = app
        .call(Method::GET, "/api/credentials")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(listed.json[0]["used_by"].as_array().unwrap().len(), 2);

    let refused = delete_credential(&app, &cookie, &id, "").await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.text);
    assert_eq!(refused.error_code(), "credential_in_use");
    let message = refused.json["error"]["message"].as_str().unwrap();
    assert!(message.contains("Support chatbot"), "{message}");
    assert!(message.contains("Sales report"), "{message}");
    refused.assert_no_secrets(&[SECRET_TOKEN], "delete refused");

    let refused_false = delete_credential(&app, &cookie, &id, "?confirm=false").await;
    assert_eq!(refused_false.status, StatusCode::CONFLICT);
    // The credential is still there.
    assert_eq!(
        get_credential(&app, &cookie, &id).await.status,
        StatusCode::OK
    );

    let confirmed = delete_credential(&app, &cookie, &id, "?confirm=true").await;
    assert_eq!(
        confirmed.status,
        StatusCode::NO_CONTENT,
        "{}",
        confirmed.text
    );
    assert_eq!(
        get_credential(&app, &cookie, &id).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn published_versions_count_as_credential_use() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let created = create_credential(
        &app,
        &cookie,
        json!({ "name": "AI", "type": "ai", "data": { "base_url": "http://localhost:11434/v1" } }),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    let id = created.json["id"].as_str().unwrap().to_owned();

    let workflow_id = seed_workflow(
        &app,
        "Summarize",
        vec![node(
            "summarize",
            "ai.generate",
            json!({ "credential": id }),
        )],
    )
    .await;
    app.store
        .publish(Publish {
            workflow_id,
            expected_revision: 1,
            version_id: VersionId::new(),
            name: "First".to_owned(),
            description: String::new(),
            triggers: Vec::new(),
            now: app.clock.now(),
        })
        .await
        .unwrap();

    // The draft no longer references the credential, but the published version does.
    let record = app.store.get_workflow(workflow_id).await.unwrap().unwrap();
    let mut draft = record.draft.clone();
    draft.nodes.clear();
    app.store
        .save_draft(workflow_id, record.revision, draft, app.clock.now())
        .await
        .unwrap();

    let viewed = get_credential(&app, &cookie, &id).await;
    assert_eq!(
        viewed.json["used_by"].as_array().unwrap().len(),
        1,
        "{}",
        viewed.text
    );
    assert_eq!(viewed.json["used_by"][0]["name"], json!("Summarize"));

    let refused = delete_credential(&app, &cookie, &id, "").await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(refused.error_code(), "credential_in_use");
}

#[tokio::test]
async fn ai_connection_test_and_model_list_use_the_mock_server() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", format!("Bearer {API_KEY}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "llama3.2" }, { "id": "qwen2.5" }]
        })))
        .mount(&server)
        .await;

    let created = create_credential(
        &app,
        &cookie,
        json!({
            "name": "Local",
            "type": "ai",
            "data": { "base_url": format!("{}/v1", server.uri()), "api_key": API_KEY },
        }),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    let id = created.json["id"].as_str().unwrap().to_owned();

    let tested = test_credential(&app, &cookie, &id).await;
    assert_eq!(tested.status, StatusCode::OK, "{}", tested.text);
    assert_eq!(tested.json["ok"], json!(true), "{}", tested.text);
    assert_eq!(tested.json["message"], json!("Connected."));
    tested.assert_no_secrets(&[API_KEY], "test pass");

    let models = credential_models(&app, &cookie, &id).await;
    assert_eq!(models.status, StatusCode::OK, "{}", models.text);
    assert_eq!(models.json, json!(["llama3.2", "qwen2.5"]));
    models.assert_no_secrets(&[API_KEY], "models pass");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);

    // A provider error that echoes the key comes back safe.
    let broken = MockServer::start().await;
    let echoed = format!("Incorrect API key provided: {API_KEY}");
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "error": { "message": echoed }
        })))
        .mount(&broken)
        .await;
    let failed_credential = create_credential(
        &app,
        &cookie,
        json!({
            "name": "Broken",
            "type": "ai",
            "data": { "base_url": format!("{}/v1", broken.uri()), "api_key": API_KEY },
        }),
    )
    .await;
    assert_eq!(failed_credential.status, StatusCode::CREATED);
    let failed_id = failed_credential.json["id"].as_str().unwrap().to_owned();

    let tested = test_credential(&app, &cookie, &failed_id).await;
    assert_eq!(tested.status, StatusCode::OK, "{}", tested.text);
    assert_eq!(tested.json["ok"], json!(false), "{}", tested.text);
    let message = tested.json["message"].as_str().unwrap();
    assert!(message.contains("401"), "{message}");
    assert!(message.contains("Check the API key"), "{message}");
    tested.assert_no_secrets(&[API_KEY], "test failure");

    let models = credential_models(&app, &cookie, &failed_id).await;
    assert_eq!(
        models.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        models.text
    );
    assert_eq!(models.error_code(), "models_unavailable");
    models.assert_no_secrets(&[API_KEY], "models failure");

    // An unreachable provider fails safely.
    let stopped = MockServer::start().await;
    let stopped_uri = stopped.uri();
    drop(stopped);
    let unreachable = create_credential(
        &app,
        &cookie,
        json!({
            "name": "Stopped",
            "type": "ai",
            "data": { "base_url": format!("{stopped_uri}/v1"), "api_key": API_KEY },
        }),
    )
    .await;
    assert_eq!(unreachable.status, StatusCode::CREATED);
    let unreachable_id = unreachable.json["id"].as_str().unwrap().to_owned();
    let tested = test_credential(&app, &cookie, &unreachable_id).await;
    assert_eq!(tested.status, StatusCode::OK, "{}", tested.text);
    assert_eq!(tested.json["ok"], json!(false), "{}", tested.text);
    tested.assert_no_secrets(&[API_KEY], "test unreachable");

    // Types without a connection test are refused, and non-AI credentials have no
    // model list.
    let bearer = create_credential(
        &app,
        &cookie,
        json!({ "name": "Token", "type": "bearer", "data": { "token": SECRET_TOKEN } }),
    )
    .await;
    assert_eq!(bearer.status, StatusCode::CREATED);
    let bearer_id = bearer.json["id"].as_str().unwrap().to_owned();
    let tested = test_credential(&app, &cookie, &bearer_id).await;
    assert_eq!(
        tested.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        tested.text
    );
    assert_eq!(tested.error_code(), "not_testable");
    tested.assert_no_secrets(&[SECRET_TOKEN], "not testable");
    let models = credential_models(&app, &cookie, &bearer_id).await;
    assert_eq!(
        models.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        models.text
    );
    assert_eq!(models.error_code(), "validation_failed");
    models.assert_no_secrets(&[SECRET_TOKEN], "no models");

    // Missing credentials are 404 for both routes.
    let missing = "00000000-0000-7000-8000-000000000000";
    for (method, path) in [
        (Method::POST, format!("/api/credentials/{missing}/test")),
        (Method::GET, format!("/api/credentials/{missing}/models")),
    ] {
        let response = app.call(method, &path).session(&cookie).send().await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl LogBuffer {
    fn contents(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

struct LogWriter(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuffer {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LogWriter(Arc::clone(&self.0))
    }
}

#[tokio::test]
async fn no_response_or_log_contains_a_known_secret() {
    let logs = LogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let secrets = [SECRET_TOKEN, API_KEY, NEW_API_KEY, BOT_TOKEN];

    // A provider that echoes the key in its error.
    let provider = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "error": { "message": format!("Bad key {NEW_API_KEY}") }
        })))
        .mount(&provider)
        .await;

    let mut responses = Vec::new();
    let mut check = |response: TestResponse, context: &str| {
        response.assert_no_secrets(&secrets, context);
        for secret in secrets {
            assert!(
                !logs.contents().contains(secret),
                "{context}: the logs leaked a secret: {}",
                logs.contents()
            );
        }
        responses.push(response);
    };

    let created = create_credential(
        &app,
        &cookie,
        json!({
            "name": "Provider",
            "type": "ai",
            "data": { "base_url": format!("{}/v1", provider.uri()), "api_key": API_KEY },
        }),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    let ai_id = created.json["id"].as_str().unwrap().to_owned();
    check(created, "create ai");

    let bearer = create_credential(
        &app,
        &cookie,
        json!({ "name": "Token", "type": "bearer", "data": { "token": SECRET_TOKEN } }),
    )
    .await;
    assert_eq!(bearer.status, StatusCode::CREATED, "{}", bearer.text);
    let bearer_id = bearer.json["id"].as_str().unwrap().to_owned();
    check(bearer, "create bearer");

    let bot = create_credential(
        &app,
        &cookie,
        json!({ "name": "Bot", "type": "telegram", "data": { "token": BOT_TOKEN } }),
    )
    .await;
    assert_eq!(bot.status, StatusCode::CREATED, "{}", bot.text);
    let bot_id = bot.json["id"].as_str().unwrap().to_owned();
    check(bot, "create telegram");

    check(get_credential(&app, &cookie, &ai_id).await, "get ai");
    check(
        app.call(Method::GET, "/api/credentials")
            .cookie(&cookie)
            .send()
            .await,
        "list credentials",
    );

    check(
        update_credential(
            &app,
            &cookie,
            &ai_id,
            json!({ "name": "Provider 2", "type": "ai", "data": { "api_key": NEW_API_KEY } }),
        )
        .await,
        "update ai",
    );

    check(test_credential(&app, &cookie, &ai_id).await, "test ai");
    check(credential_models(&app, &cookie, &ai_id).await, "models ai");

    // Validation errors must not echo submitted values either.
    check(
        create_credential(
            &app,
            &cookie,
            json!({
                "name": "",
                "type": "bearer",
                "data": { "token": SECRET_TOKEN, "extra": NEW_API_KEY },
            }),
        )
        .await,
        "invalid credential",
    );

    // A credential that cannot be decrypted fails internally and logs without values.
    let stored = app
        .store
        .get_credential(bearer_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let mut corrupted = stored.clone();
    corrupted.blob.ciphertext[0] ^= 0xff;
    app.store.update_credential(corrupted).await.unwrap();
    let failed = get_credential(&app, &cookie, &bearer_id).await;
    assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR);
    check(failed, "decrypt failure");
    assert!(
        logs.contents().contains("internal error"),
        "the log capture works: {}",
        logs.contents()
    );

    check(
        delete_credential(&app, &cookie, &bearer_id, "").await,
        "delete bearer",
    );

    // Delete needs confirmation only when in use; these are unused.
    check(
        delete_credential(&app, &cookie, &bot_id, "").await,
        "delete bot",
    );
    check(
        delete_credential(&app, &cookie, &ai_id, "").await,
        "delete ai",
    );

    // Variables and settings round-trip without touching credentials.
    check(
        app.call(Method::PUT, "/api/variables")
            .session(&cookie)
            .json(json!({ "support_email": "help@example.com" }))
            .send()
            .await,
        "put variables",
    );
    check(
        app.call(Method::PUT, "/api/settings")
            .session(&cookie)
            .json(json!({
                "timezone": "America/Santo_Domingo",
                "run_retention_days": 14,
                "public_url": "https://ironpipe.example.com",
                "max_concurrent_runs": 4,
            }))
            .send()
            .await,
        "put settings",
    );

    assert!(!responses.is_empty());
    for secret in secrets {
        assert!(
            !logs.contents().contains(secret),
            "logs: {}",
            logs.contents()
        );
    }
}
