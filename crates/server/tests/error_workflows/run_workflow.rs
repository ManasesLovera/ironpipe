use std::time::Duration;

use ironpipe_core::{RunMode, RunStatus, WorkflowId};
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Respond, ResponseTemplate, matchers::any};

use crate::helpers::{
    call_workflow_definition, children_of, create_draft, echo_child_definition,
    failing_child_definition, http_child_definition, item, no_call_trigger_definition, publish_new,
    start_manual, step_output,
};
use crate::support::{HeldServer, TestApp};

struct DelayedById;

impl Respond for DelayedById {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let id: u64 = request
            .url
            .path()
            .rsplit('/')
            .next()
            .and_then(|part| part.parse().ok())
            .unwrap_or(0);
        let delay = match id {
            0 => 150,
            1 => 0,
            _ => 60,
        };
        ResponseTemplate::new(200)
            .set_body_json(json!({ "id": id }))
            .set_delay(Duration::from_millis(delay))
    }
}

#[tokio::test]
async fn mode_all_waits_for_the_child_and_returns_its_output() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let (child_id, _) = publish_new(&app, echo_child_definition("Echo child")).await;
    let parent = call_workflow_definition("Parent", child_id, "all", true, None);
    let parent_id = app.seed_workflow(parent).await;

    let run_id = start_manual(
        &app,
        &cookie,
        parent_id,
        vec![item(json!({ "id": 1 })), item(json!({ "id": 2 }))],
    )
    .await;
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(
        stored.run.status,
        RunStatus::Success,
        "{:?}",
        stored.run.error
    );
    let output = step_output(&stored, "call");
    assert_eq!(
        output
            .iter()
            .map(|item| json!(item.json))
            .collect::<Vec<_>>(),
        vec![json!({ "id": 1, "seen": 1 }), json!({ "id": 2, "seen": 2 }),]
    );

    let children = children_of(&app, run_id).await;
    assert_eq!(children.len(), 1);
    let child = app.wait_terminal(children[0].id).await;
    assert_eq!(child.run.status, RunStatus::Success);
    let parent_link = child.run.run.parent.as_ref().expect("parent link");
    assert_eq!(parent_link.run_id, run_id);
    assert_eq!(parent_link.node_id, "call");
    assert_eq!(parent_link.depth, 1);
    assert_eq!(child.run.run.mode, RunMode::Manual);
    assert_eq!(child.run.run.input.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn per_item_results_keep_input_order_when_children_finish_out_of_order() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(DelayedById)
        .mount(&server)
        .await;
    let child_url = format!("{}/items/{{{{ $json.id }}}}", server.uri());
    let (child_id, _) = publish_new(&app, http_child_definition("Delayed child", &child_url)).await;
    let parent = call_workflow_definition("Parent", child_id, "each", true, Some(3));
    let parent_id = app.seed_workflow(parent).await;

    let items = vec![
        item(json!({ "id": 0 })),
        item(json!({ "id": 1 })),
        item(json!({ "id": 2 })),
    ];
    let run_id = start_manual(&app, &cookie, parent_id, items).await;
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(
        stored.run.status,
        RunStatus::Success,
        "{:?}",
        stored.run.error
    );
    let output = step_output(&stored, "call");
    let ids: Vec<Value> = output
        .iter()
        .map(|item| item.json["body"]["id"].clone())
        .collect();
    assert_eq!(ids, vec![json!(0), json!(1), json!(2)]);

    let children = children_of(&app, run_id).await;
    assert_eq!(children.len(), 3);
    for child in &children {
        let child = app.wait_terminal(child.id).await;
        let parent_link = child.run.run.parent.as_ref().expect("parent link");
        assert_eq!(parent_link.run_id, run_id);
        assert_eq!(parent_link.node_id, "call");
        assert_eq!(child.run.run.input.len(), 1);
    }
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 3);
}

#[tokio::test]
async fn continuing_without_waiting_links_parent_and_child_runs() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mut held = HeldServer::start().await;
    let (child_id, _) = publish_new(&app, http_child_definition("Slow child", &held.url)).await;
    let parent = call_workflow_definition("Parent", child_id, "all", false, None);
    let parent_id = app.seed_workflow(parent).await;

    let run_id = start_manual(&app, &cookie, parent_id, vec![item(json!({}))]).await;
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(
        stored.run.status,
        RunStatus::Success,
        "{:?}",
        stored.run.error
    );
    let output = step_output(&stored, "call");
    assert_eq!(output.len(), 1);
    let started_id = output[0].json["run_id"].as_str().unwrap().to_owned();

    let children = children_of(&app, run_id).await;
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].id.to_string(), started_id);
    let child = app.load_run(children[0].id).await;
    let parent_link = child.run.run.parent.as_ref().expect("parent link");
    assert_eq!(parent_link.run_id, run_id);
    assert_eq!(parent_link.node_id, "call");
    assert!(
        !child.run.status.is_terminal(),
        "the parent must not wait for the child"
    );

    held.release();
    let child = app.wait_terminal(children[0].id).await;
    assert_eq!(child.run.status, RunStatus::Success);
    assert_eq!(child.run.run.parent.unwrap().run_id, run_id);
}

#[tokio::test]
async fn clear_errors_when_target_is_unpublished_or_has_no_call_trigger() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let draft_child = WorkflowId::new();
    create_draft(&app, draft_child, echo_child_definition("Draft child")).await;
    let parent_id = app
        .seed_workflow(call_workflow_definition(
            "Parent of draft",
            draft_child,
            "all",
            true,
            None,
        ))
        .await;
    let run_id = start_manual(&app, &cookie, parent_id, vec![item(json!({}))]).await;
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Failed);
    let error = stored.run.error.expect("run error");
    assert_eq!(error.node_id.as_deref(), Some("call"));
    assert_eq!(error.error.code, "workflow_not_published");
    assert!(
        error.error.message.contains("Draft child"),
        "{}",
        error.error.message
    );
    assert!(
        error.error.message.contains("is not published"),
        "{}",
        error.error.message
    );

    let (no_call_id, _) = publish_new(&app, no_call_trigger_definition("No call")).await;
    let parent_id = app
        .seed_workflow(call_workflow_definition(
            "Parent of no-call",
            no_call_id,
            "all",
            true,
            None,
        ))
        .await;
    let run_id = start_manual(&app, &cookie, parent_id, vec![item(json!({}))]).await;
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Failed);
    let error = stored.run.error.expect("run error");
    assert_eq!(error.node_id.as_deref(), Some("call"));
    assert_eq!(error.error.code, "no_workflow_trigger");
    assert!(
        error.error.message.contains("No call"),
        "{}",
        error.error.message
    );
    assert!(
        error.error.message.contains("Run from another workflow"),
        "{}",
        error.error.message
    );
}

#[tokio::test]
async fn child_failure_names_the_child_run_and_step() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let (child_id, _) = publish_new(&app, failing_child_definition("Explosive child")).await;
    let parent_id = app
        .seed_workflow(call_workflow_definition(
            "Parent", child_id, "all", true, None,
        ))
        .await;

    let run_id = start_manual(&app, &cookie, parent_id, vec![item(json!({}))]).await;
    let stored = app.wait_terminal(run_id).await;
    assert_eq!(stored.run.status, RunStatus::Failed);
    let children = children_of(&app, run_id).await;
    assert_eq!(children.len(), 1);
    let child_run_id = children[0].id;
    let child = app.wait_terminal(child_run_id).await;
    assert_eq!(child.run.status, RunStatus::Failed);

    let error = stored.run.error.expect("run error");
    assert_eq!(error.node_id.as_deref(), Some("call"));
    assert_eq!(error.error.code, "child_failed");
    assert!(
        error.error.message.contains(&child_run_id.to_string()),
        "{}",
        error.error.message
    );
    assert!(
        error.error.message.contains("explode"),
        "{}",
        error.error.message
    );
    assert!(
        error.error.message.contains("Child exploded."),
        "{}",
        error.error.message
    );
    let details = error.error.details.expect("details");
    assert_eq!(details["run_id"], json!(child_run_id.to_string()));
    assert_eq!(details["node_id"], json!("explode"));
}
