//! Delivering the resume link before pausing and showing it in the run detail.

use axum::http::{HeaderName, Method, StatusCode};
use ironpipe_core::{NodeSpec, RunStatus, testkit::WorkflowBuilder};
use serde_json::json;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::{TestApp, resume_path};

#[tokio::test]
async fn approval_link_is_delivered_in_the_webhook_response_and_run_detail() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow = WorkflowBuilder::new("Webhook approval")
        .spec(NodeSpec::new("hook", "trigger.webhook").with_params(json!({
            "path": "wake-approval",
            "method": "POST",
            "authentication": "none",
            "response_mode": "respond_step"
        })))
        .spec(
            NodeSpec::new("approve", "logic.approval").with_params(json!({
                "message": "Approve the webhook request?",
                "details": "Order details here",
                "notify": "webhook"
            })),
        )
        .spec(
            NodeSpec::new("approved_step", "logic.set").with_params(json!({
                "mode": "add_replace",
                "fields": [{ "path": "branch", "type": "string", "value": "approved" }]
            })),
        )
        .edge("hook", "approve")
        .connect("approve", "approved", "approved_step", "main")
        .build();
    let id = app.create_workflow(&cookie, &workflow).await;
    app.publish(&cookie, &id, "v1").await;

    let hook = app
        .call(Method::POST, "/hook/wake-approval")
        .json(json!({ "order": 7 }))
        .send()
        .await;
    assert_eq!(hook.status, StatusCode::OK, "{}", hook.text);
    assert_eq!(
        hook.header(HeaderName::from_static("content-type"))
            .as_deref(),
        Some("application/json")
    );
    let link = hook.json["resume_url"]
        .as_str()
        .expect("resume_url in webhook response")
        .to_owned();
    assert_eq!(hook.json["kind"], json!("approval"));
    assert_eq!(hook.json["step_id"], json!("approve"));
    let run_id = hook.json["run_id"]
        .as_str()
        .expect("run id")
        .parse()
        .expect("valid run id");
    assert_eq!(link, app.resume_link(&cookie, run_id).await);

    app.wait_waiting(run_id).await;
    // The owner sees the same link in the run detail.
    let detail = app.run_detail(&cookie, run_id).await;
    assert!(
        detail.to_string().contains(&link),
        "run detail must show the resume link: {detail}"
    );
    let page = app.get(&resume_path(&app, &link)).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text);
    assert!(page.text.contains("Approve the webhook request?"));
    assert!(page.text.contains("Order details here"));

    let path = resume_path(&app, &link);
    let approved = app
        .call(Method::POST, &path)
        .form(&[("decision", "approved")])
        .send()
        .await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.text);
    let done = app.wait_terminal(run_id).await;
    assert_eq!(done.run.status, RunStatus::Success);
    let step = done
        .steps
        .iter()
        .find(|step| step.node_id == "approved_step")
        .unwrap();
    assert_eq!(
        step.output.as_ref().unwrap()["main"][0].json["branch"],
        json!("approved")
    );
}

#[tokio::test]
async fn http_notification_posts_the_link_with_a_credential_before_pausing() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/notify"))
        .and(header("authorization", "Bearer notify-secret-token"))
        .and(body_partial_json(json!({
            "step_id": "approve",
            "kind": "approval"
        })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let credential = app
        .call(Method::POST, "/api/credentials")
        .session(&cookie)
        .json(json!({
            "name": "Notifier",
            "type": "bearer",
            "data": { "token": "notify-secret-token" }
        }))
        .send()
        .await;
    assert_eq!(
        credential.status,
        StatusCode::CREATED,
        "{}",
        credential.text
    );
    let credential_id = credential.json["id"].as_str().unwrap().to_owned();

    let workflow = WorkflowBuilder::new("HTTP notification approval")
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(
            NodeSpec::new("approve", "logic.approval").with_params(json!({
                "message": "Approve?",
                "details": "Details",
                "notify": "http",
                "notify_url": format!("{}/notify", server.uri()),
                "notify_auth": "bearer",
                "notify_bearer": credential_id
            })),
        )
        .spec(
            NodeSpec::new("approved_step", "logic.set").with_params(json!({
                "mode": "add_replace",
                "fields": [{ "path": "branch", "type": "string", "value": "approved" }]
            })),
        )
        .edge("start", "approve")
        .connect("approve", "approved", "approved_step", "main")
        .build();
    let id = app.create_workflow(&cookie, &workflow).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(run).await;
    server.verify().await;

    let detail = app.run_detail(&cookie, run).await;
    assert!(
        !detail.to_string().contains("notify-secret-token"),
        "the credential value must never appear in run data"
    );
    let link = app.resume_link(&cookie, run).await;
    let path = resume_path(&app, &link);
    let approved = app
        .call(Method::POST, &path)
        .form(&[("decision", "approved"), ("comment", "ok")])
        .send()
        .await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.text);
    let done = app.wait_terminal(run).await;
    assert_eq!(done.run.status, RunStatus::Success);
    let step = done
        .steps
        .iter()
        .find(|step| step.node_id == "approved_step")
        .unwrap();
    assert_eq!(
        step.output.as_ref().unwrap()["main"][0].json["branch"],
        json!("approved")
    );
}

#[tokio::test]
async fn failed_http_notification_does_not_pause_the_workflow() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/notify"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let workflow = WorkflowBuilder::new("Failing notification")
        .spec(NodeSpec::new("start", "trigger.manual"))
        .spec(
            NodeSpec::new("approve", "logic.approval").with_params(json!({
                "message": "Approve?",
                "notify": "http",
                "notify_url": format!("{}/notify", server.uri())
            })),
        )
        .edge("start", "approve")
        .build();
    let id = app.create_workflow(&cookie, &workflow).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    let failed = app.wait_terminal(run).await;
    assert_eq!(failed.run.status, RunStatus::Failed);
    let step = failed
        .steps
        .iter()
        .find(|step| step.node_id == "approve")
        .unwrap();
    assert_eq!(step.error.as_ref().unwrap().code, "notify_failed");
    assert!(step.error.as_ref().unwrap().retryable);
    assert!(app.store.list_suspensions(run).await.unwrap().is_empty());
}

#[tokio::test]
async fn resume_links_use_the_configured_public_url() {
    let app = TestApp::with_public_url("https://ironpipe.example.test").await;
    let cookie = app.setup().await;
    let workflow = crate::support::approval_workflow("Public URL?", "", json!({}));
    let id = app.create_workflow(&cookie, &workflow).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(run).await;
    let link = app.resume_link(&cookie, run).await;
    assert!(
        link.starts_with("https://ironpipe.example.test/resume/"),
        "{link}"
    );
    let path = resume_path(&app, &link);
    let page = app.get(&path).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text);
    assert!(page.text.contains("Public URL?"));
}

#[tokio::test]
async fn resume_links_use_the_public_url_without_background_services() {
    let app = TestApp::routes_only_with_public_url("https://embedded.example.test").await;
    let cookie = app.setup().await;
    let workflow = crate::support::approval_workflow("Embedded URL?", "", json!({}));
    let id = app.create_workflow(&cookie, &workflow).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(run).await;
    let link = app.resume_link(&cookie, run).await;
    assert!(
        link.starts_with("https://embedded.example.test/resume/"),
        "{link}"
    );
}
