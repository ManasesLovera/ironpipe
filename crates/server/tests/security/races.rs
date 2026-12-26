//! Race condition tests: owner setup, single-use resume links, and test
//! listeners claimed by one request.

use axum::http::{Method, StatusCode};
use futures_util::future::join_all;
use serde_json::{Value, json};

use crate::support::{
    PASSWORD, TestApp, edge_port, extract_resume_link, node, resume_path, set_params, workflow,
};

fn approval_workflow() -> Value {
    workflow(
        "Approval",
        vec![
            node("start", "trigger.manual", json!({})),
            node(
                "approve",
                "logic.approval",
                json!({
                    "message": "Approve?",
                    "details": "Race check",
                    "allow_comment": true,
                    "approve_label": "Approve",
                    "reject_label": "Reject",
                }),
            ),
            node("done", "logic.set", set_params("branch", json!("done"))),
        ],
        vec![
            edge_port("start", "main", "approve", "main"),
            edge_port("approve", "approved", "done", "main"),
            edge_port("approve", "rejected", "done", "main"),
            edge_port("approve", "timeout", "done", "main"),
        ],
    )
}

#[tokio::test]
async fn concurrent_setup_creates_exactly_one_owner() {
    let app = TestApp::memory().await;
    let attempts = (0..4).map(|_| {
        app.call(Method::POST, "/api/setup")
            .json(json!({ "full_name": "Ada Lovelace", "email": "ada@example.com", "password": PASSWORD, "timezone": "UTC" }))
    });
    let responses = join_all(attempts.map(|call| async move { call.send().await })).await;
    let ok = responses
        .iter()
        .filter(|response| response.status == StatusCode::OK)
        .count();
    let conflicts = responses
        .iter()
        .filter(|response| response.status == StatusCode::CONFLICT)
        .count();
    assert_eq!(ok, 1, "exactly one setup must win");
    assert_eq!(conflicts, 3, "the others must see setup_done");
    for response in &responses {
        if response.status == StatusCode::CONFLICT {
            assert_eq!(response.error_code(), "setup_done");
        }
    }
    let state = app.get("/api/setup").await;
    assert_eq!(state.json["required"], json!(false));
    let winner = responses
        .iter()
        .find(|response| response.status == StatusCode::OK)
        .unwrap()
        .set_cookie_cookie()
        .expect("winning session cookie");
    let me = app
        .call(Method::GET, "/api/me")
        .cookie(&winner)
        .send()
        .await;
    assert_eq!(me.status, StatusCode::OK);
}

#[tokio::test]
async fn concurrent_resume_submissions_continue_the_run_once() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let id = app.create_workflow(&cookie, approval_workflow()).await;
    let run = app.run_draft(&cookie, &id, json!({ "order": 1 })).await;
    let detail = app.wait_status(&cookie, run, "waiting").await;
    let path = resume_path(&app, &extract_resume_link(&detail).expect("resume link"));

    let first = app
        .call(Method::POST, &path)
        .form(&[("decision", "approved"), ("comment", "first")]);
    let second = app
        .call(Method::POST, &path)
        .form(&[("decision", "rejected"), ("comment", "second")]);
    let (a, b) = tokio::join!(first.send(), second.send());
    let mut statuses = [a.status, b.status];
    statuses.sort_by_key(StatusCode::as_u16);
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::GONE],
        "exactly one submission must win: {} / {}",
        a.text,
        b.text
    );

    let done = app.wait_terminal(&cookie, run).await;
    assert_eq!(done["status"], json!("success"), "{done}");
    // The approval step ran before and after resuming exactly once; there is one
    // completed set step downstream, not two.
    let done_steps: Vec<&Value> = done["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["node_id"] == json!("done"))
        .collect();
    assert_eq!(done_steps.len(), 1);
    assert_eq!(done_steps[0]["status"], json!("success"));
}

#[tokio::test]
async fn concurrent_test_hook_calls_claim_the_listener_once() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let draft = workflow(
        "Listen",
        vec![node(
            "hook",
            "trigger.webhook",
            json!({
                "path": "race-listen",
                "method": "POST",
                "authentication": "none",
                "response_mode": "immediate",
            }),
        )],
        vec![],
    );
    let id = app.create_workflow(&cookie, draft).await;
    let listening = app
        .call(Method::POST, &format!("/api/workflows/{id}/listen"))
        .session(&cookie)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(listening.status, StatusCode::OK, "{}", listening.text);

    let calls = (0..4).map(|index| {
        app.call(Method::POST, "/hook-test/race-listen")
            .json(json!({ "n": index }))
    });
    let responses = join_all(calls.map(|call| async move { call.send().await })).await;
    let accepted: Vec<_> = responses
        .iter()
        .filter(|response| response.status == StatusCode::ACCEPTED)
        .collect();
    let missing: Vec<_> = responses
        .iter()
        .filter(|response| response.status == StatusCode::NOT_FOUND)
        .collect();
    assert_eq!(accepted.len(), 1, "one test event must start one run");
    assert_eq!(missing.len(), 3);
    let run_id: ironpipe_core::RunId = accepted[0].json["run_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let done = app.wait_terminal(&cookie, run_id).await;
    assert_eq!(done["status"], json!("success"), "{done}");

    // Once consumed, the listener no longer accepts events.
    let after = app
        .call(Method::POST, "/hook-test/race-listen")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(after.status, StatusCode::NOT_FOUND);
}
