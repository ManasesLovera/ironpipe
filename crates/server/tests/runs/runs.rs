use std::collections::BTreeMap;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use ironpipe_core::{
    Clock, Item, JsonMap, NodeSpec, RunId, RunMode, RunStatus, VersionId,
    store::{NewRun, Publish, RunStore, WorkflowStore},
    testkit::WorkflowBuilder,
};
use serde_json::{Value, json};

use crate::support::{HeldServer, TestApp, http_workflow, set_workflow};

async fn start_manual(app: &TestApp, cookie: &str, workflow_id: &str, body: Value) -> RunId {
    let response = app
        .call(Method::POST, &format!("/api/workflows/{workflow_id}/run"))
        .session(cookie)
        .json(body)
        .send()
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text);
    let run_id = response.json["run_id"].as_str().expect("run_id");
    run_id.parse().unwrap()
}

fn item(message: &str) -> Item {
    let mut map = JsonMap::new();
    map.insert("message".to_owned(), Value::String(message.to_owned()));
    Item::new(map)
}

#[tokio::test]
async fn manual_run_of_a_draft_passes_input_and_returns_step_data_lazily() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow_id = app
        .seed_workflow(set_workflow("Draft run", "hello {{ $json.message }}"))
        .await;

    let run_id = start_manual(
        &app,
        &cookie,
        &workflow_id.to_string(),
        json!({ "input": [{ "json": { "message": "world" } }] }),
    )
    .await;
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);
    assert_eq!(stored.run.run.mode, RunMode::Manual);
    assert_eq!(stored.run.run.trigger_node, "start");
    assert_eq!(stored.run.run.version_id, None);

    let detail = app
        .call(Method::GET, &format!("/api/runs/{run_id}"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(detail.status, StatusCode::OK, "{}", detail.text);
    assert_eq!(detail.json["id"], json!(run_id.to_string()));
    assert_eq!(detail.json["workflow_name"], json!("Draft run"));
    assert_eq!(detail.json["status"], json!("success"));
    assert_eq!(detail.json["trigger_node"], json!("start"));
    assert_eq!(detail.json["mode"], json!("manual"));
    assert_eq!(detail.json["definition"]["name"], json!("Draft run"));
    let steps = detail.json["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    let ids: Vec<&str> = steps
        .iter()
        .map(|step| step["node_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["start", "set"]);
    assert_eq!(steps[0]["status"], json!("success"));
    assert_eq!(steps[0]["item_counts"], json!({ "main": 1 }));
    // Large step data is not part of the run detail.
    assert!(steps[0].get("input").is_none());
    assert!(steps[0].get("output").is_none());
    assert_eq!(steps[1]["status"], json!("success"));

    let data = app
        .call(Method::GET, &format!("/api/runs/{run_id}/steps/set/data"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(data.status, StatusCode::OK, "{}", data.text);
    assert_eq!(
        data.json["input"]["main"][0]["json"]["message"],
        json!("world")
    );
    assert_eq!(
        data.json["output"]["main"][0]["json"]["greeting"],
        json!("hello world")
    );

    let missing_step = app
        .call(Method::GET, &format!("/api/runs/{run_id}/steps/nope/data"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(missing_step.status, StatusCode::NOT_FOUND);
    assert_eq!(missing_step.error_code(), "not_found");
}

#[tokio::test]
async fn manual_run_without_input_passes_one_empty_item() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow = WorkflowBuilder::new("Stops")
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(NodeSpec::new("stop", "logic.stop").with_params(json!({ "message": "boom" })))
        .edge("start", "stop")
        .build();
    let workflow_id = app.seed_workflow(workflow).await.to_string();

    for body in [json!({}), json!({ "input": null }), json!({ "input": [] })] {
        let run_id = start_manual(&app, &cookie, &workflow_id, body.clone()).await;
        let stored = app.wait_terminal(run_id).await;
        assert_eq!(stored.run.status, RunStatus::Failed, "{body}");
        let error = stored.run.error.expect("run error");
        assert_eq!(error.node_id.as_deref(), Some("stop"), "{body}");
        assert_eq!(stored.run.run.input, [Item::default()], "{body}");
    }

    // Given items are passed as they are.
    let body = json!({ "input": [{ "json": {} }, { "json": { "message": "two" } }] });
    let run_id = start_manual(&app, &cookie, &workflow_id, body).await;
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.run.input, [Item::default(), item("two")]);
}

#[tokio::test]
async fn manual_run_honours_target_step_and_trigger_choice() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow = WorkflowBuilder::new("Targeted")
        .spec(
            NodeSpec::new("webhook", "trigger.webhook").with_params(json!({ "path": "test-path" })),
        )
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(NodeSpec::new("middle", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [{ "path": "middle", "type": "string", "value": "yes" }]
        })))
        .spec(NodeSpec::new("end", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [{ "path": "end", "type": "string", "value": "yes" }]
        })))
        .edge("start", "middle")
        .edge("middle", "end")
        .edge("webhook", "end")
        .build();
    let workflow_id = app.seed_workflow(workflow).await;

    // No trigger chosen: the manual trigger is preferred over the webhook trigger.
    let input = json!({ "input": [{ "json": {} }] });
    let run_id = start_manual(&app, &cookie, &workflow_id.to_string(), input.clone()).await;
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.run.trigger_node, "start");
    assert_eq!(stored.steps.len(), 3);

    let mut targeted_body = input.clone();
    targeted_body["trigger_node"] = json!("start");
    targeted_body["target_node"] = json!("middle");
    let targeted = start_manual(&app, &cookie, &workflow_id.to_string(), targeted_body).await;
    let stored = app.wait_terminal(targeted).await;
    assert_eq!(stored.run.status, RunStatus::Success);
    let ids: Vec<&str> = stored
        .steps
        .iter()
        .map(|step| step.node_id.as_str())
        .collect();
    assert_eq!(ids, ["start", "middle"]);

    // The webhook trigger can be chosen explicitly with its own path.
    let mut webhook_body = input.clone();
    webhook_body["trigger_node"] = json!("webhook");
    webhook_body["target_node"] = json!("end");
    let webhook = start_manual(&app, &cookie, &workflow_id.to_string(), webhook_body).await;
    let stored = app.wait_terminal(webhook).await;
    assert_eq!(stored.run.status, RunStatus::Success);
    let ids: Vec<&str> = stored
        .steps
        .iter()
        .map(|step| step.node_id.as_str())
        .collect();
    assert_eq!(ids, ["webhook", "end"]);
}

#[tokio::test]
async fn manual_run_uses_mock_output_only_for_drafts() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow = WorkflowBuilder::new("Mocked")
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(
            NodeSpec::new("call", "action.http")
                .with_params(json!({ "method": "GET", "url": "http://127.0.0.1:1/never" })),
        )
        .edge("start", "call")
        .build();
    let mut workflow = workflow;
    workflow.nodes[1].mock_output = Some(vec![item("mocked")]);
    let workflow_id = app.seed_workflow(workflow).await;

    let run_id = start_manual(
        &app,
        &cookie,
        &workflow_id.to_string(),
        json!({ "input": [{ "json": {} }] }),
    )
    .await;
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);
    let call = stored
        .steps
        .iter()
        .find(|step| step.node_id == "call")
        .unwrap();
    assert_eq!(call.output.as_ref().unwrap()["main"][0], item("mocked"));
}

#[tokio::test]
async fn manual_run_validates_trigger_target_and_workflow() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow_id = app.seed_workflow(set_workflow("Validated", "x")).await;
    let path = format!("/api/workflows/{workflow_id}/run");

    let bad_trigger = app
        .call(Method::POST, &path)
        .session(&cookie)
        .json(json!({ "trigger_node": "set" }))
        .send()
        .await;
    assert_eq!(bad_trigger.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad_trigger.error_code(), "validation_failed");
    assert_eq!(
        bad_trigger.json["error"]["issues"][0]["path"],
        json!("trigger_node")
    );
    assert_eq!(
        bad_trigger.json["error"]["message"],
        json!("The step set is not a trigger.")
    );
    assert_eq!(
        bad_trigger.json["error"]["issues"][0]["message"],
        bad_trigger.json["error"]["message"]
    );

    let unknown_trigger = app
        .call(Method::POST, &path)
        .session(&cookie)
        .json(json!({ "trigger_node": "nope" }))
        .send()
        .await;
    assert_eq!(unknown_trigger.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        unknown_trigger.json["error"]["issues"][0]["path"],
        json!("trigger_node")
    );

    let unknown_target = app
        .call(Method::POST, &path)
        .session(&cookie)
        .json(json!({ "target_node": "nope" }))
        .send()
        .await;
    assert_eq!(unknown_target.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        unknown_target.json["error"]["issues"][0]["path"],
        json!("target_node")
    );
    assert_eq!(
        unknown_target.json["error"]["message"],
        json!("The step nope does not exist.")
    );

    let plain = WorkflowBuilder::new("Plain")
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(NodeSpec::new("a", "logic.set"))
        .spec(NodeSpec::new("b", "logic.set"))
        .edge("start", "a")
        .build();
    let plain_id = app.seed_workflow(plain).await;
    let unreachable = app
        .call(Method::POST, &format!("/api/workflows/{plain_id}/run"))
        .session(&cookie)
        .json(json!({ "target_node": "b" }))
        .send()
        .await;
    assert_eq!(unreachable.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        unreachable.json["error"]["issues"][0]["path"],
        json!("target_node")
    );
    assert_eq!(
        unreachable.json["error"]["message"],
        unreachable.json["error"]["issues"][0]["message"]
    );

    let missing = app
        .call(
            Method::POST,
            &format!("/api/workflows/{}/run", ironpipe_core::WorkflowId::new()),
        )
        .session(&cookie)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let no_trigger = WorkflowBuilder::new("No trigger")
        .spec(NodeSpec::new("set", "logic.set"))
        .build();
    let no_trigger_id = app.seed_workflow(no_trigger).await;
    let invalid = app
        .call(Method::POST, &format!("/api/workflows/{no_trigger_id}/run"))
        .session(&cookie)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(invalid.error_code(), "validation_failed");

    app.store
        .set_archived(workflow_id, true, app.clock.now())
        .await
        .unwrap();
    let archived = app
        .call(Method::POST, &path)
        .session(&cookie)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(archived.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn run_list_filters_and_pages_with_a_cursor() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow_id = app.seed_workflow(set_workflow("Listed", "x")).await;
    let other_id = app.seed_workflow(set_workflow("Other", "x")).await;
    let definition = set_workflow("Listed", "x");

    let mut created = Vec::new();
    let cases = [
        (RunMode::Manual, RunStatus::Success),
        (RunMode::Manual, RunStatus::Failed),
        (RunMode::Published, RunStatus::Success),
        (RunMode::Manual, RunStatus::Queued),
    ];
    for (mode, status) in cases {
        app.clock.advance(Duration::from_millis(10));
        let run_id = RunId::new();
        app.store
            .create_run(NewRun {
                id: run_id,
                workflow_id,
                version_id: None,
                definition: definition.clone(),
                trigger_node: "start".to_owned(),
                mode,
                input: Vec::new(),
                target_node: None,
                reuse: BTreeMap::new(),
                parent: None,
                dedupe_key: None,
                created_at: app.clock.now(),
            })
            .await
            .unwrap();
        if status != RunStatus::Queued {
            app.store
                .set_run_status(run_id, status, None, app.clock.now())
                .await
                .unwrap();
        }
        created.push(run_id);
    }
    app.clock.advance(Duration::from_millis(10));
    let other_run = RunId::new();
    app.store
        .create_run(NewRun {
            id: other_run,
            workflow_id: other_id,
            version_id: None,
            definition: set_workflow("Other", "x"),
            trigger_node: "start".to_owned(),
            mode: RunMode::Manual,
            input: Vec::new(),
            target_node: None,
            reuse: BTreeMap::new(),
            parent: None,
            dedupe_key: None,
            created_at: app.clock.now(),
        })
        .await
        .unwrap();

    let all = app
        .call(Method::GET, "/api/runs")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.text);
    let runs = all.json["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 5);
    // Newest first.
    assert_eq!(runs[0]["id"], json!(other_run.to_string()));
    assert_eq!(runs[1]["id"], json!(created[3].to_string()));
    assert_eq!(all.json["next"], json!(null));

    let filtered = app
        .call(
            Method::GET,
            &format!("/api/runs?workflow_id={workflow_id}&mode=manual&status=success"),
        )
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(filtered.status, StatusCode::OK);
    let runs = filtered.json["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["id"], json!(created[0].to_string()));

    let first_page = app
        .call(
            Method::GET,
            &format!("/api/runs?workflow_id={workflow_id}&limit=2"),
        )
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(first_page.status, StatusCode::OK);
    let page_runs = first_page.json["runs"].as_array().unwrap();
    assert_eq!(page_runs.len(), 2);
    assert_eq!(page_runs[0]["id"], json!(created[3].to_string()));
    assert_eq!(page_runs[1]["id"], json!(created[2].to_string()));
    let next = &first_page.json["next"];
    assert_eq!(next["id"], json!(created[2].to_string()));
    let created_at = next["created_at"].as_str().unwrap();
    let next_page = app
        .call(
            Method::GET,
            &format!(
                "/api/runs?workflow_id={workflow_id}&limit=2&after_created_at={}&after_id={}",
                urlencode(created_at),
                created[2]
            ),
        )
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(next_page.status, StatusCode::OK, "{}", next_page.text);
    let next_runs = next_page.json["runs"].as_array().unwrap();
    assert_eq!(next_runs.len(), 2);
    assert_eq!(next_runs[0]["id"], json!(created[1].to_string()));
    assert_eq!(next_runs[1]["id"], json!(created[0].to_string()));
    assert_eq!(next_page.json["next"], json!(null));

    let bad_queries = [
        "/api/runs?status=bogus".to_owned(),
        "/api/runs?mode=bogus".to_owned(),
        "/api/runs?workflow_id=bogus".to_owned(),
        "/api/runs?limit=0".to_owned(),
        "/api/runs?limit=101".to_owned(),
        format!("/api/runs?after_id={}", created[0]),
        "/api/runs?after_created_at=2026-01-01T00:00:00Z".to_owned(),
    ];
    for bad in bad_queries {
        let response = app.call(Method::GET, &bad).cookie(&cookie).send().await;
        assert_eq!(
            response.status,
            StatusCode::BAD_REQUEST,
            "{bad}: {}",
            response.text
        );
        assert_eq!(response.error_code(), "malformed_request");
    }
}

fn urlencode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

#[tokio::test]
async fn deleting_and_cancelling_runs() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mut held = HeldServer::start().await;
    let workflow_id = app.seed_workflow(http_workflow("Active", &held.url)).await;
    let run_id = start_manual(
        &app,
        &cookie,
        &workflow_id.to_string(),
        json!({ "input": [{ "json": {} }] }),
    )
    .await;
    held.wait_started().await;

    let active_delete = app
        .call(Method::DELETE, &format!("/api/runs/{run_id}"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(active_delete.status, StatusCode::CONFLICT);
    assert_eq!(active_delete.error_code(), "run_active");

    held.release();
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);

    let deleted = app
        .call(Method::DELETE, &format!("/api/runs/{run_id}"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = app
        .call(Method::GET, &format!("/api/runs/{run_id}"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let delete_again = app
        .call(Method::DELETE, &format!("/api/runs/{run_id}"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(delete_again.status, StatusCode::NOT_FOUND);

    // Cancelling an active run ends it as cancelled; a second cancel conflicts.
    let mut held = HeldServer::start().await;
    let workflow_id = app
        .seed_workflow(http_workflow("Cancelled", &held.url))
        .await;
    let run_id = start_manual(
        &app,
        &cookie,
        &workflow_id.to_string(),
        json!({ "input": [{ "json": {} }] }),
    )
    .await;
    held.wait_started().await;
    let retry_active = app
        .call(Method::POST, &format!("/api/runs/{run_id}/retry"))
        .session(&cookie)
        .json(json!({ "version": "original" }))
        .send()
        .await;
    assert_eq!(retry_active.status, StatusCode::CONFLICT);
    assert_eq!(retry_active.error_code(), "run_active");

    let cancel = app
        .call(Method::POST, &format!("/api/runs/{run_id}/cancel"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(cancel.status, StatusCode::NO_CONTENT, "{}", cancel.text);
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Cancelled);
    held.release();

    let cancel_again = app
        .call(Method::POST, &format!("/api/runs/{run_id}/cancel"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(cancel_again.status, StatusCode::CONFLICT);
    let missing = app
        .call(Method::POST, &format!("/api/runs/{}/cancel", RunId::new()))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn retry_uses_original_trigger_data_and_chosen_version() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow_id = app
        .seed_workflow(set_workflow("Retry", "first {{ $json.message }}"))
        .await;

    let original = start_manual(
        &app,
        &cookie,
        &workflow_id.to_string(),
        json!({ "input": [{ "json": { "message": "value" } }] }),
    )
    .await;
    let stored = app.wait_terminal(original).await;
    assert_eq!(stored.run.status, RunStatus::Success);
    let original_detail = app
        .call(Method::GET, &format!("/api/runs/{original}/steps/set/data"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(
        original_detail.json["output"]["main"][0]["json"]["greeting"],
        json!("first value")
    );

    // Change the draft after the original run ended.
    let workflow = app.store.get_workflow(workflow_id).await.unwrap().unwrap();
    app.store
        .save_draft(
            workflow_id,
            workflow.revision,
            set_workflow("Retry", "second {{ $json.message }}"),
            app.clock.now(),
        )
        .await
        .unwrap();

    let current = app
        .call(Method::POST, &format!("/api/runs/{original}/retry"))
        .session(&cookie)
        .json(json!({ "version": "current" }))
        .send()
        .await;
    assert_eq!(current.status, StatusCode::ACCEPTED, "{}", current.text);
    let current_id: RunId = current.json["run_id"].as_str().unwrap().parse().unwrap();
    let stored = app.wait_terminal(current_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);
    assert_eq!(stored.run.run.version_id, None);
    assert_eq!(stored.run.run.input, vec![item("value")]);
    let data = app
        .call(
            Method::GET,
            &format!("/api/runs/{current_id}/steps/set/data"),
        )
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(
        data.json["output"]["main"][0]["json"]["greeting"],
        json!("second value")
    );

    let original_retry = app
        .call(Method::POST, &format!("/api/runs/{original}/retry"))
        .session(&cookie)
        .json(json!({ "version": "original" }))
        .send()
        .await;
    assert_eq!(original_retry.status, StatusCode::ACCEPTED);
    let original_retry_id: RunId = original_retry.json["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let _stored = app.wait_terminal(original_retry_id).await;
    let data = app
        .call(
            Method::GET,
            &format!("/api/runs/{original_retry_id}/steps/set/data"),
        )
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(
        data.json["output"]["main"][0]["json"]["greeting"],
        json!("first value")
    );

    let invalid = app
        .call(Method::POST, &format!("/api/runs/{original}/retry"))
        .session(&cookie)
        .json(json!({ "version": "latest" }))
        .send()
        .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let missing = app
        .call(Method::POST, &format!("/api/runs/{}/retry", RunId::new()))
        .session(&cookie)
        .json(json!({ "version": "original" }))
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn retry_current_uses_the_current_published_version() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow_id = app
        .seed_workflow(set_workflow("Published", "v1 {{ $json.message }}"))
        .await;
    let workflow = app.store.get_workflow(workflow_id).await.unwrap().unwrap();

    let v1_id = VersionId::new();
    app.store
        .publish(Publish {
            workflow_id,
            expected_revision: workflow.revision,
            version_id: v1_id,
            name: "Version one".to_owned(),
            description: String::new(),
            triggers: Vec::new(),
            now: app.clock.now(),
        })
        .await
        .unwrap();
    let v1 = app.store.get_version(v1_id).await.unwrap().unwrap();

    // An original run of version one that failed.
    let original = RunId::new();
    app.store
        .create_run(NewRun {
            id: original,
            workflow_id,
            version_id: Some(v1_id),
            definition: v1.definition.clone(),
            trigger_node: "start".to_owned(),
            mode: RunMode::Published,
            input: vec![item("value")],
            target_node: None,
            reuse: BTreeMap::new(),
            parent: None,
            dedupe_key: None,
            created_at: app.clock.now(),
        })
        .await
        .unwrap();
    app.store
        .set_run_status(original, RunStatus::Failed, None, app.clock.now())
        .await
        .unwrap();

    // Save and publish version two.
    let workflow = app.store.get_workflow(workflow_id).await.unwrap().unwrap();
    let saved = app
        .store
        .save_draft(
            workflow_id,
            workflow.revision,
            set_workflow("Published", "v2 {{ $json.message }}"),
            app.clock.now(),
        )
        .await
        .unwrap();
    let v2_id = VersionId::new();
    app.store
        .publish(Publish {
            workflow_id,
            expected_revision: saved.revision,
            version_id: v2_id,
            name: "Version two".to_owned(),
            description: String::new(),
            triggers: Vec::new(),
            now: app.clock.now(),
        })
        .await
        .unwrap();

    let current = app
        .call(Method::POST, &format!("/api/runs/{original}/retry"))
        .session(&cookie)
        .json(json!({ "version": "current" }))
        .send()
        .await;
    assert_eq!(current.status, StatusCode::ACCEPTED, "{}", current.text);
    let current_id: RunId = current.json["run_id"].as_str().unwrap().parse().unwrap();
    let stored = app.wait_terminal(current_id).await;
    assert_eq!(stored.run.status, RunStatus::Success);
    assert_eq!(stored.run.run.version_id, Some(v2_id));
    let data = app
        .call(
            Method::GET,
            &format!("/api/runs/{current_id}/steps/set/data"),
        )
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(
        data.json["output"]["main"][0]["json"]["greeting"],
        json!("v2 value")
    );

    let original_retry = app
        .call(Method::POST, &format!("/api/runs/{original}/retry"))
        .session(&cookie)
        .json(json!({ "version": "original" }))
        .send()
        .await;
    assert_eq!(original_retry.status, StatusCode::ACCEPTED);
    let id: RunId = original_retry.json["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let stored = app.wait_terminal(id).await;
    assert_eq!(stored.run.run.version_id, Some(v1_id));
    let data = app
        .call(Method::GET, &format!("/api/runs/{id}/steps/set/data"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(
        data.json["output"]["main"][0]["json"]["greeting"],
        json!("v1 value")
    );

    // Unpublishing leaves no current version for a published run.
    app.store
        .unpublish(workflow_id, app.clock.now())
        .await
        .unwrap();
    let unpublished = app
        .call(Method::POST, &format!("/api/runs/{original}/retry"))
        .session(&cookie)
        .json(json!({ "version": "current" }))
        .send()
        .await;
    assert_eq!(unpublished.status, StatusCode::CONFLICT);
    assert_eq!(unpublished.error_code(), "not_published");
}

#[tokio::test]
async fn retry_current_with_missing_trigger_reports_trigger_field() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow_id = app
        .seed_workflow(set_workflow("Retry trigger", "x {{ $json.message }}"))
        .await;
    let original = start_manual(
        &app,
        &cookie,
        &workflow_id.to_string(),
        json!({ "input": [{ "json": { "message": "value" } }] }),
    )
    .await;
    app.wait_terminal(original).await;

    // The current draft renamed the trigger step.
    let workflow = app.store.get_workflow(workflow_id).await.unwrap().unwrap();
    let renamed = WorkflowBuilder::new("Retry trigger")
        .spec(NodeSpec::new("other", "trigger.manual"))
        .spec(NodeSpec::new("set", "logic.set").with_params(json!({
            "mode": "add_replace",
            "fields": [{ "path": "greeting", "type": "string", "value": "x" }]
        })))
        .edge("other", "set")
        .build();
    app.store
        .save_draft(workflow_id, workflow.revision, renamed, app.clock.now())
        .await
        .unwrap();

    let retry = app
        .call(Method::POST, &format!("/api/runs/{original}/retry"))
        .session(&cookie)
        .json(json!({ "version": "current" }))
        .send()
        .await;
    assert_eq!(
        retry.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        retry.text
    );
    assert_eq!(retry.error_code(), "validation_failed");
    assert_eq!(
        retry.json["error"]["issues"][0]["path"],
        json!("trigger_node")
    );
    assert!(
        retry.json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("trigger step start")
    );
    assert_eq!(
        retry.json["error"]["message"],
        retry.json["error"]["issues"][0]["message"]
    );
}

#[tokio::test]
async fn invalid_run_ids_return_not_found() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    for path in [
        "/api/runs/not-a-run",
        "/api/runs/not-a-run/steps/start/data",
    ] {
        let response = app.call(Method::GET, path).cookie(&cookie).send().await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(response.error_code(), "not_found");
    }
}
