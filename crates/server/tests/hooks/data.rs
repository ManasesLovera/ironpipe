//! Request data, body parsing, method and path matching, and body limits.

use std::net::SocketAddr;

use axum::http::{HeaderName, Method, StatusCode};
use ironpipe_core::RunId;
use ironpipe_server::ConfigOverrides;
use serde_json::{Value, json};

use crate::support::{
    TestApp, create_workflow_and_publish, edge, node, webhook_params, webhook_set_workflow,
    workflow,
};

async fn trigger_item(app: &TestApp, run_id: RunId) -> Value {
    let stored = app.wait_terminal(run_id).await;
    let step = stored
        .steps
        .iter()
        .find(|step| step.node_id == "hook")
        .expect("trigger step");
    let output = step.output.as_ref().expect("trigger output");
    let items = output.get("main").expect("main port");
    assert_eq!(items.len(), 1);
    Value::Object(items[0].json.clone())
}

fn run_id(response: &crate::support::TestResponse) -> RunId {
    response.json["run_id"]
        .as_str()
        .expect("run_id")
        .parse()
        .expect("valid run id")
}

#[tokio::test]
async fn request_item_has_the_expected_fields_and_no_auth_headers() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow("Shape", "item-shape", json!({})),
    )
    .await;

    let response = app
        .call(Method::POST, "/hook/item-shape?x=1&x=2&y=hello")
        .header(HeaderName::from_static("authorization"), "Bearer secret")
        .header(HeaderName::from_static("proxy-authorization"), "Basic abc")
        .header(HeaderName::from_static("cookie"), "ironpipe_session=evil")
        .header(HeaderName::from_static("x-custom"), "Value")
        .json(json!({ "a": 1 }))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text);
    let item = trigger_item(&app, run_id(&response)).await;
    let object = item.as_object().expect("item object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["address", "body", "headers", "method", "query"],
        "{item}"
    );
    assert_eq!(item["method"], json!("POST"));
    assert_eq!(item["query"], json!({ "x": ["1", "2"], "y": "hello" }));
    assert_eq!(item["body"], json!({ "a": 1 }));
    assert_eq!(item["address"], json!(null));

    let headers = item["headers"].as_object().expect("headers object");
    assert_eq!(headers.get("x-custom"), Some(&json!("Value")));
    assert!(headers.contains_key("content-type"));
    assert!(!headers.contains_key("authorization"));
    assert!(!headers.contains_key("proxy-authorization"));
    assert!(!headers.contains_key("cookie"));
    assert!(!item.to_string().contains("secret"));
}

#[tokio::test]
async fn request_item_records_the_client_address() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow("Address", "item-address", json!({})),
    )
    .await;
    let response = app
        .call(Method::POST, "/hook/item-address")
        .with_addr(SocketAddr::from(([198, 51, 100, 7], 4321)))
        .json(json!({}))
        .send()
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text);
    let item = trigger_item(&app, run_id(&response)).await;
    assert_eq!(item["address"], json!("198.51.100.7"));
}

#[tokio::test]
async fn parses_json_form_text_and_empty_bodies() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow("Bodies", "parse-bodies", json!({})),
    )
    .await;

    let form = app
        .call(Method::POST, "/hook/parse-bodies?q=a&q=b")
        .raw_body("a=1&b=two&a=3", "application/x-www-form-urlencoded")
        .send()
        .await;
    assert_eq!(form.status, StatusCode::ACCEPTED, "{}", form.text);
    let item = trigger_item(&app, run_id(&form)).await;
    assert_eq!(item["body"], json!({ "a": ["1", "3"], "b": "two" }));
    assert_eq!(item["query"], json!({ "q": ["a", "b"] }));

    let text = app
        .call(Method::POST, "/hook/parse-bodies")
        .raw_body("hello world", "text/plain")
        .send()
        .await;
    assert_eq!(text.status, StatusCode::ACCEPTED, "{}", text.text);
    let item = trigger_item(&app, run_id(&text)).await;
    assert_eq!(item["body"], json!("hello world"));

    let empty = app.call(Method::POST, "/hook/parse-bodies").send().await;
    assert_eq!(empty.status, StatusCode::ACCEPTED, "{}", empty.text);
    let item = trigger_item(&app, run_id(&empty)).await;
    assert_eq!(item["body"], json!(null));

    let json_suffix = app
        .call(Method::POST, "/hook/parse-bodies")
        .raw_body("{\"ok\":true}", "application/vnd.api+json")
        .send()
        .await;
    assert_eq!(
        json_suffix.status,
        StatusCode::ACCEPTED,
        "{}",
        json_suffix.text
    );
    let item = trigger_item(&app, run_id(&json_suffix)).await;
    assert_eq!(item["body"], json!({ "ok": true }));

    let bad_json = app
        .call(Method::POST, "/hook/parse-bodies")
        .raw_body("{bad", "application/json")
        .send()
        .await;
    assert_eq!(bad_json.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_json.error_code(), "malformed_request");
    assert_eq!(bad_json.json["error"]["run_id"], json!(null));

    let bad_text = app
        .call(Method::POST, "/hook/parse-bodies")
        .raw_body(vec![0xff, 0xfe], "text/plain")
        .send()
        .await;
    assert_eq!(bad_text.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_text.error_code(), "malformed_request");
}

#[tokio::test]
async fn matches_methods_paths_and_prefers_exact_methods() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    create_workflow_and_publish(
        &app,
        &cookie,
        workflow(
            "Get only",
            vec![
                node(
                    "hook",
                    "trigger.webhook",
                    webhook_params("match-get", json!({ "method": "GET" })),
                ),
                node(
                    "set",
                    "logic.set",
                    json!({ "mode": "add_replace", "fields": [] }),
                ),
            ],
            vec![edge("hook", "set")],
        ),
    )
    .await;
    let wrong = app
        .call(Method::POST, "/hook/match-get")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(wrong.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(wrong.error_code(), "method_not_allowed");
    let get = app.call(Method::GET, "/hook/match-get").send().await;
    assert_eq!(get.status, StatusCode::ACCEPTED, "{}", get.text);

    create_workflow_and_publish(
        &app,
        &cookie,
        workflow(
            "Any method",
            vec![
                node(
                    "hook",
                    "trigger.webhook",
                    webhook_params("match-any", json!({ "method": "ANY" })),
                ),
                node(
                    "set",
                    "logic.set",
                    json!({ "mode": "add_replace", "fields": [] }),
                ),
            ],
            vec![edge("hook", "set")],
        ),
    )
    .await;
    let delete = app.call(Method::DELETE, "/hook/match-any").send().await;
    assert_eq!(delete.status, StatusCode::ACCEPTED, "{}", delete.text);

    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow("Nested", "match/nested", json!({})),
    )
    .await;
    let nested = app
        .call(Method::POST, "/hook/match/nested")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(nested.status, StatusCode::ACCEPTED, "{}", nested.text);

    let missing = app
        .call(Method::POST, "/hook/unknown-path")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.error_code(), "not_found");

    // A POST trigger wins over an ANY trigger on the same path.
    let post_id = create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow("Post only", "match-both", json!({})),
    )
    .await;
    let any_id = create_workflow_and_publish(
        &app,
        &cookie,
        workflow(
            "Any both",
            vec![
                node(
                    "hook",
                    "trigger.webhook",
                    webhook_params("match-both", json!({ "method": "ANY" })),
                ),
                node(
                    "set",
                    "logic.set",
                    json!({ "mode": "add_replace", "fields": [] }),
                ),
            ],
            vec![edge("hook", "set")],
        ),
    )
    .await;

    let post = app
        .call(Method::POST, "/hook/match-both")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(post.status, StatusCode::ACCEPTED, "{}", post.text);
    let post_run = app.wait_terminal(run_id(&post)).await;
    assert_eq!(post_run.run.run.workflow_id.to_string(), post_id);

    let get = app.call(Method::GET, "/hook/match-both").send().await;
    assert_eq!(get.status, StatusCode::ACCEPTED, "{}", get.text);
    let get_run = app.wait_terminal(run_id(&get)).await;
    assert_eq!(get_run.run.run.workflow_id.to_string(), any_id);
}

#[tokio::test]
async fn oversized_bodies_use_the_shared_error_format() {
    let app = TestApp::with_overrides(ConfigOverrides {
        max_body_bytes: Some(1024),
        ..ConfigOverrides::default()
    })
    .await;
    let cookie = app.setup().await;
    create_workflow_and_publish(
        &app,
        &cookie,
        webhook_set_workflow("Limit", "body-limit", json!({})),
    )
    .await;
    let response = app
        .call(Method::POST, "/hook/body-limit")
        .raw_body("x".repeat(4096), "text/plain")
        .send()
        .await;
    assert_eq!(response.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(response.error_code(), "body_too_large");
    assert!(response.json["error"]["message"].is_string());
    assert_eq!(response.json["error"]["run_id"], json!(null));
}
