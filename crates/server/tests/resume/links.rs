//! Resume links: pages, single-use tokens, and submissions.

use std::time::Duration;

use axum::http::{Method, StatusCode, header::HeaderName};
use ironpipe_core::{RunStatus, StepStatus};
use serde_json::{Value, json};

use crate::support::{TestApp, approval_workflow, form_fields, resume_path, wait_workflow};

const SECRET_WORKFLOW: &str = "Secret Launch Workflow";
const SECRET_MESSAGE: &str = "Classified approval message";
const SECRET_DETAILS: &str = "Top secret details";

fn step<'a>(detail: &'a Value, node_id: &str) -> &'a Value {
    detail["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["node_id"] == node_id)
        .unwrap_or_else(|| panic!("no step {node_id} in {detail}"))
}

fn step_json(state: &ironpipe_core::store::RunState, node_id: &str) -> Value {
    let step = state
        .steps
        .iter()
        .find(|step| step.node_id == node_id)
        .unwrap_or_else(|| panic!("no step {node_id}"));
    Value::Object(step.output.as_ref().unwrap()["main"][0].json.clone())
}

#[tokio::test]
async fn approval_get_ten_times_changes_nothing_and_submit_twice_acts_once() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow = approval_workflow("Approve the release?", "Version 2 details", json!({}));
    let id = app.create_workflow(&cookie, &workflow).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(run).await;

    // The owner sees the resume link in the run detail.
    let link = app.resume_link(&cookie, run).await;
    let path = resume_path(&app, &link);
    let token = path.trim_start_matches("/resume/");
    assert_eq!(token.len(), 64, "{token}");
    assert!(token.bytes().all(|b| b.is_ascii_hexdigit()), "{token}");
    let detail = app.run_detail(&cookie, run).await;
    assert_eq!(detail["status"], json!("waiting"));
    assert_eq!(step(&detail, "approve")["status"], json!("waiting"));

    let waiting = app.load_run(run).await;
    let suspensions = app.store.list_suspensions(run).await.unwrap();
    assert_eq!(suspensions.len(), 1);
    assert!(suspensions[0].claimed_at.is_none());
    assert_eq!(
        suspensions[0].token_hash.as_ref().map(|hash| hash.0.len()),
        Some(32)
    );

    // Opening the link ten times changes nothing and never resumes.
    for _ in 0..10 {
        let page = app.get(&path).await;
        assert_eq!(page.status, StatusCode::OK, "{}", page.text);
        assert!(page.text.contains("Approve the release?"), "{}", page.text);
        assert!(page.text.contains("Version 2 details"), "{}", page.text);
        assert!(page.text.contains("name=\"decision\" value=\"approved\""));
        assert!(page.text.contains("name=\"decision\" value=\"rejected\""));
        assert!(page.text.contains("name=\"comment\""));
        assert!(
            page.text.contains(&format!("action=\"{path}\"")),
            "{}",
            page.text
        );
        let csp = page
            .header(HeaderName::from_static("content-security-policy"))
            .unwrap();
        assert!(csp.contains("default-src 'none'"), "{csp}");
        assert_eq!(
            page.header(HeaderName::from_static("cache-control"))
                .as_deref(),
            Some("no-store")
        );
    }
    let after_gets = app.load_run(run).await;
    assert_eq!(after_gets, waiting);
    let suspensions = app.store.list_suspensions(run).await.unwrap();
    assert!(suspensions[0].claimed_at.is_none());

    // An invalid decision is rejected without claiming the link.
    let bad = app
        .call(Method::POST, &path)
        .form(&[("decision", "maybe"), ("comment", "Keep <b>me</b>")])
        .send()
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", bad.text);
    assert!(bad.text.contains("role=\"alert\""), "{}", bad.text);
    assert!(bad.text.contains("Choose Approve or Reject."));
    assert!(bad.text.contains("Keep &lt;b&gt;me&lt;/b&gt;"));
    assert!(!bad.text.contains("<b>me</b>"));
    assert_eq!(app.load_run(run).await, waiting);

    // Submitting the approval continues the approved branch with the comment.
    let submitted = app
        .call(Method::POST, &path)
        .form(&[("decision", "approved"), ("comment", "Looks good")])
        .send()
        .await;
    assert_eq!(submitted.status, StatusCode::OK, "{}", submitted.text);
    assert!(submitted.text.contains("Approved"), "{}", submitted.text);
    assert!(!submitted.text.contains("<form"), "{}", submitted.text);

    let done = app.wait_terminal(run).await;
    assert_eq!(done.run.status, RunStatus::Success);
    let approved = step_json(&done, "approved_step");
    assert_eq!(approved["branch"], json!("approved"));
    assert_eq!(
        approved["approval"],
        json!({ "decision": "approved", "comment": "Looks good" })
    );
    let rejected = done
        .steps
        .iter()
        .find(|step| step.node_id == "rejected_step")
        .unwrap();
    assert_eq!(rejected.status, StepStatus::Skipped);
    let timeout = done
        .steps
        .iter()
        .find(|step| step.node_id == "timeout_step")
        .unwrap();
    assert_eq!(timeout.status, StepStatus::Skipped);

    // Submitting the same link again changes nothing and says it was used.
    let again = app
        .call(Method::POST, &path)
        .form(&[("decision", "rejected"), ("comment", "Again")])
        .send()
        .await;
    assert_eq!(again.status, StatusCode::GONE, "{}", again.text);
    assert!(again.text.contains("already used"), "{}", again.text);
    assert_eq!(app.load_run(run).await, done);
    let after_get = app.get(&path).await;
    assert_eq!(after_get.status, StatusCode::GONE, "{}", after_get.text);
}

#[tokio::test]
async fn concurrent_approval_submissions_continue_once() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow = approval_workflow("Approve?", "Details", json!({}));
    let id = app.create_workflow(&cookie, &workflow).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(run).await;
    let path = resume_path(&app, &app.resume_link(&cookie, run).await);

    let first = app
        .call(Method::POST, &path)
        .form(&[("decision", "approved"), ("comment", "first")])
        .send();
    let second = app
        .call(Method::POST, &path)
        .form(&[("decision", "rejected"), ("comment", "second")])
        .send();
    let (a, b) = tokio::join!(first, second);
    let mut statuses = [a.status, b.status];
    statuses.sort_by_key(|status| status.as_u16());
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::GONE],
        "exactly one submission wins: {} / {}",
        a.text,
        b.text
    );

    let done = app.wait_terminal(run).await;
    assert_eq!(done.run.status, RunStatus::Success);
    let approval = done
        .steps
        .iter()
        .find(|step| step.node_id == "approve")
        .unwrap();
    assert_eq!(approval.attempts, 2);
    assert_eq!(approval.status, StepStatus::Success);
    let branch = step_json(&done, "approved_step").get("branch").cloned();
    let rejected = done
        .steps
        .iter()
        .find(|step| step.node_id == "rejected_step")
        .unwrap();
    match branch {
        Some(value) if value == json!("approved") => {
            assert_eq!(rejected.status, StepStatus::Skipped);
        }
        _ => {
            assert_eq!(
                step_json(&done, "rejected_step")["branch"],
                json!("rejected")
            );
        }
    }
}

#[tokio::test]
async fn unknown_and_used_tokens_reveal_nothing_about_the_workflow() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow = approval_workflow(SECRET_MESSAGE, SECRET_DETAILS, json!({}));
    let id = app.create_workflow(&cookie, &workflow).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(run).await;
    let path = resume_path(&app, &app.resume_link(&cookie, run).await);

    let secrets = [
        SECRET_WORKFLOW,
        SECRET_MESSAGE,
        SECRET_DETAILS,
        "Approval workflow",
        "Approve the",
    ];
    let assert_no_secrets = |text: &str, context: &str| {
        for secret in secrets {
            assert!(
                !text.contains(secret),
                "{context} leaked {secret:?}: {text}"
            );
        }
    };

    let unknown_token = "ab".repeat(32);
    let unknown_get = app.get(&format!("/resume/{unknown_token}")).await;
    assert_eq!(unknown_get.status, StatusCode::NOT_FOUND);
    assert!(
        unknown_get.text.contains("Link not found"),
        "{}",
        unknown_get.text
    );
    assert_no_secrets(&unknown_get.text, "unknown GET");
    let unknown_post = app
        .call(Method::POST, &format!("/resume/{unknown_token}"))
        .form(&[("decision", "approved")])
        .send()
        .await;
    assert_eq!(unknown_post.status, StatusCode::NOT_FOUND);
    assert_no_secrets(&unknown_post.text, "unknown POST");

    let malformed = app.get("/resume/short").await;
    assert_eq!(malformed.status, StatusCode::NOT_FOUND);
    assert_no_secrets(&malformed.text, "malformed GET");

    // Use the real link, then check the used pages too.
    let used_post_first = app
        .call(Method::POST, &path)
        .form(&[("decision", "approved")])
        .send()
        .await;
    assert_eq!(used_post_first.status, StatusCode::OK);
    app.wait_terminal(run).await;

    let used_get = app.get(&path).await;
    assert_eq!(used_get.status, StatusCode::GONE, "{}", used_get.text);
    assert!(used_get.text.contains("already used"), "{}", used_get.text);
    assert_no_secrets(&used_get.text, "used GET");
    let used_post = app
        .call(Method::POST, &path)
        .form(&[("decision", "approved")])
        .send()
        .await;
    assert_eq!(used_post.status, StatusCode::GONE, "{}", used_post.text);
    assert_no_secrets(&used_post.text, "used POST");
}

#[tokio::test]
async fn expired_approval_link_shows_expired_and_does_not_resume() {
    let app = TestApp::routes_only().await;
    let cookie = app.setup().await;
    let workflow = approval_workflow(
        SECRET_MESSAGE,
        SECRET_DETAILS,
        json!({ "timeout_ms": 1000 }),
    );
    let id = app.create_workflow(&cookie, &workflow).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(run).await;
    let path = resume_path(&app, &app.resume_link(&cookie, run).await);

    app.advance(Duration::from_millis(1001));
    let page = app.get(&path).await;
    assert_eq!(page.status, StatusCode::GONE, "{}", page.text);
    assert!(page.text.contains("expired"), "{}", page.text);
    assert!(!page.text.contains(SECRET_MESSAGE));
    assert!(!page.text.contains(SECRET_DETAILS));
    assert!(!page.text.contains(SECRET_WORKFLOW));
    let submit = app
        .call(Method::POST, &path)
        .form(&[("decision", "approved")])
        .send()
        .await;
    assert_eq!(submit.status, StatusCode::GONE, "{}", submit.text);
    assert!(submit.text.contains("expired"), "{}", submit.text);
    assert!(!submit.text.contains(SECRET_MESSAGE));
    let state = app.load_run(run).await;
    assert_eq!(state.run.status, RunStatus::Waiting);
    let suspensions = app.store.list_suspensions(run).await.unwrap();
    assert!(suspensions[0].claimed_at.is_none());
}

#[tokio::test]
async fn approval_page_escapes_every_owner_text() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let xss = "\"><script>alert('xss')</script>";
    let workflow = approval_workflow(
        &format!("Approve {xss}"),
        &format!("Details {xss} <img src=x onerror=alert(1)>"),
        json!({
            "approve_label": format!("Ship {xss}"),
            "reject_label": format!("Hold {xss}")
        }),
    );
    let id = app.create_workflow(&cookie, &workflow).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(run).await;
    let path = resume_path(&app, &app.resume_link(&cookie, run).await);

    let page = app.get(&path).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text);
    assert!(!page.text.contains("<script"), "{}", page.text);
    assert!(!page.text.contains("<img"), "{}", page.text);
    assert!(
        page.text
            .contains("&lt;script&gt;alert(&#39;xss&#39;)&lt;/script&gt;"),
        "{}",
        page.text
    );
    let bad = app
        .call(Method::POST, &path)
        .form(&[("decision", "nope"), ("comment", "<b>typed</b>")])
        .send()
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!bad.text.contains("<b>typed</b>"), "{}", bad.text);
    assert!(
        bad.text.contains("&lt;b&gt;typed&lt;/b&gt;"),
        "{}",
        bad.text
    );
}

#[tokio::test]
async fn form_wait_renders_validates_and_resumes_once() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow = wait_workflow(json!({
        "mode": "form",
        "title": "Tell us <b>more</b>",
        "description": "Extra \"info\" <script>alert(1)</script>",
        "fields": form_fields(),
        "submit_label": "Send note"
    }));
    let id = app.create_workflow(&cookie, &workflow).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(run).await;
    let path = resume_path(&app, &app.resume_link(&cookie, run).await);

    let page = app.get(&path).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text);
    assert!(
        page.text.contains("Tell us &lt;b&gt;more&lt;/b&gt;"),
        "{}",
        page.text
    );
    assert!(
        page.text.contains("Extra &quot;info&quot;"),
        "{}",
        page.text
    );
    assert!(!page.text.contains("<script"), "{}", page.text);
    assert!(!page.text.contains("<b>more</b>"), "{}", page.text);
    assert!(page.text.contains("name=\"note\""), "{}", page.text);
    assert!(page.text.contains("name=\"agree\""), "{}", page.text);
    assert!(page.text.contains("Send note"), "{}", page.text);
    assert!(
        page.text
            .contains(&format!("method=\"post\" action=\"{path}\"")),
        "{}",
        page.text
    );
    let csp = page
        .header(HeaderName::from_static("content-security-policy"))
        .unwrap();
    assert!(csp.contains("default-src 'none'"), "{csp}");

    // Missing required field keeps the page and does not resume.
    let invalid = app
        .call(Method::POST, &path)
        .form(&[("agree", "1")])
        .send()
        .await;
    assert_eq!(
        invalid.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        invalid.text
    );
    assert!(invalid.text.contains("Enter a value."), "{}", invalid.text);
    assert_eq!(app.load_run(run).await.run.status, RunStatus::Waiting);

    let submitted = app
        .call(Method::POST, &path)
        .form(&[("note", "Keep <b>value</b>"), ("agree", "1")])
        .send()
        .await;
    assert_eq!(submitted.status, StatusCode::OK, "{}", submitted.text);
    assert!(submitted.text.contains("continue"), "{}", submitted.text);
    assert!(!submitted.text.contains("<form"), "{}", submitted.text);

    let done = app.wait_terminal(run).await;
    assert_eq!(done.run.status, RunStatus::Success);
    let output = step_json(&done, "main_step");
    assert_eq!(output["branch"], json!("main"));
    assert_eq!(output["order"], json!(1));
    assert_eq!(output["note"], json!("Keep <b>value</b>"));
    assert_eq!(output["agree"], json!(true));

    let again = app
        .call(Method::POST, &path)
        .form(&[("note", "Second"), ("agree", "1")])
        .send()
        .await;
    assert_eq!(again.status, StatusCode::GONE, "{}", again.text);
    assert_eq!(app.load_run(run).await, done);
}

#[tokio::test]
async fn webhook_wait_never_resumes_on_get_and_accepts_post_payload() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow = wait_workflow(json!({
        "mode": "webhook",
        "title": "Awaiting call",
        "description": "Send the payment result."
    }));
    let id = app.create_workflow(&cookie, &workflow).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(run).await;
    let path = resume_path(&app, &app.resume_link(&cookie, run).await);

    for _ in 0..3 {
        let page = app.get(&path).await;
        assert_eq!(page.status, StatusCode::OK, "{}", page.text);
        assert!(page.text.contains("Awaiting call"), "{}", page.text);
        assert!(
            page.text.contains("Send the payment result."),
            "{}",
            page.text
        );
        assert!(
            page.text.contains("does not change anything"),
            "{}",
            page.text
        );
    }
    assert_eq!(app.load_run(run).await.run.status, RunStatus::Waiting);

    let submitted = app
        .call(Method::POST, &path)
        .json(json!({ "status": "paid", "order": 9 }))
        .send()
        .await;
    assert_eq!(submitted.status, StatusCode::OK, "{}", submitted.text);
    assert_eq!(submitted.json["ok"], json!(true));

    let done = app.wait_terminal(run).await;
    assert_eq!(done.run.status, RunStatus::Success);
    let output = step_json(&done, "main_step");
    assert_eq!(output["branch"], json!("main"));
    assert_eq!(output["status"], json!("paid"));
    assert_eq!(output["order"], json!(9));

    let again = app
        .call(Method::POST, &path)
        .json(json!({ "status": "again" }))
        .send()
        .await;
    assert_eq!(again.status, StatusCode::GONE, "{}", again.text);
    assert_eq!(again.json["error"]["code"], json!("link_used"));
    assert!(!again.text.contains("Awaiting call"));
    let used_get = app.get(&path).await;
    assert_eq!(used_get.status, StatusCode::GONE, "{}", used_get.text);
    assert!(used_get.text.contains("already used"), "{}", used_get.text);
}

#[tokio::test]
async fn webhook_wait_accepts_form_and_text_payloads() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let workflow = wait_workflow(json!({ "mode": "webhook" }));
    let id = app.create_workflow(&cookie, &workflow).await;

    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    app.wait_waiting(run).await;
    let path = resume_path(&app, &app.resume_link(&cookie, run).await);
    let form = app
        .call(Method::POST, &path)
        .form(&[("status", "form")])
        .send()
        .await;
    assert_eq!(form.status, StatusCode::OK, "{}", form.text);
    let done = app.wait_terminal(run).await;
    assert_eq!(step_json(&done, "main_step")["status"], json!("form"));

    let run = app.run_draft(&cookie, &id, json!({ "order": 2 })).await;
    app.wait_waiting(run).await;
    let path = resume_path(&app, &app.resume_link(&cookie, run).await);
    let text = app
        .call(Method::POST, &path)
        .raw_body("plain text", "text/plain")
        .send()
        .await;
    assert_eq!(text.status, StatusCode::OK, "{}", text.text);
    let done = app.wait_terminal(run).await;
    assert_eq!(
        step_json(&done, "main_step")["submitted"],
        json!("plain text")
    );
}
