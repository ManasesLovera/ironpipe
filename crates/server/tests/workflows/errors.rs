//! Error responses of the workflow API, one test per code and status.

use axum::http::{Method, StatusCode};
use serde_json::json;

use crate::helpers::{
    app, create, incomplete_workflow, manual_workflow, publish, publish_with, save,
};

const MISSING: &str = "0193a5e0-0000-7000-8000-000000000000";

#[tokio::test]
async fn workflow_routes_require_authentication() {
    let app = crate::support::TestApp::new().await;
    let response = app.get("/api/workflows").await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    assert_eq!(response.error_code(), "unauthenticated");
}

#[tokio::test]
async fn malformed_requests_report_the_shared_error_shape() {
    let (app, cookie) = app().await;

    let syntax = app
        .call(Method::POST, "/api/workflows")
        .session(&cookie)
        .raw_body("{not json", "application/json")
        .send()
        .await;
    assert_eq!(syntax.status, StatusCode::BAD_REQUEST);
    assert_eq!(syntax.error_code(), "malformed_request");
    assert_eq!(syntax.json["error"]["run_id"], json!(null));
    assert_eq!(syntax.json["error"]["issues"], json!([]));

    let wrong_type = app
        .call(Method::POST, "/api/workflows")
        .session(&cookie)
        .raw_body("{}", "text/plain")
        .send()
        .await;
    assert_eq!(wrong_type.status, StatusCode::BAD_REQUEST);
    assert_eq!(wrong_type.error_code(), "malformed_request");

    let missing_revision = app
        .call(Method::PUT, &format!("/api/workflows/{MISSING}"))
        .session(&cookie)
        .json(json!({ "draft": manual_workflow("No revision") }))
        .send()
        .await;
    assert_eq!(missing_revision.status, StatusCode::BAD_REQUEST);
    assert_eq!(missing_revision.error_code(), "malformed_request");

    let bad_shape = app
        .call(Method::POST, "/api/workflows")
        .session(&cookie)
        .json(json!({ "draft": { "format": 1, "unknown": true } }))
        .send()
        .await;
    assert_eq!(bad_shape.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad_shape.error_code(), "validation_failed");
    let issues = bad_shape.json["error"]["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 1, "{}", bad_shape.text);
    assert_eq!(issues[0]["node_id"], json!(null));
    assert!(issues[0]["message"].is_string());

    let bad_restore = app
        .call(
            Method::POST,
            &format!("/api/workflows/{MISSING}/versions/{MISSING}/restore"),
        )
        .session(&cookie)
        .raw_body("{oops", "application/json")
        .send()
        .await;
    assert_eq!(bad_restore.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_restore.error_code(), "malformed_request");
}

#[tokio::test]
async fn missing_workflows_and_invalid_ids_are_not_found() {
    let (app, cookie) = app().await;

    for (method, path) in [
        (Method::GET, format!("/api/workflows/{MISSING}")),
        (Method::DELETE, format!("/api/workflows/{MISSING}")),
        (Method::GET, format!("/api/workflows/{MISSING}/export")),
        (Method::GET, format!("/api/workflows/{MISSING}/versions")),
        (Method::POST, format!("/api/workflows/{MISSING}/duplicate")),
        (Method::POST, format!("/api/workflows/{MISSING}/unpublish")),
    ] {
        let response = app.call(method, &path).session(&cookie).send().await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(response.error_code(), "not_found", "{path}");
    }

    let put = save(&app, &cookie, MISSING, 1, manual_workflow("Missing")).await;
    assert_eq!(put.status, StatusCode::NOT_FOUND);
    assert_eq!(put.error_code(), "not_found");

    let publish_missing = publish(&app, &cookie, MISSING, "v1").await;
    assert_eq!(publish_missing.status, StatusCode::NOT_FOUND);
    assert_eq!(publish_missing.error_code(), "not_found");

    let restore_missing = app
        .call(
            Method::POST,
            &format!("/api/workflows/{MISSING}/versions/{MISSING}/restore"),
        )
        .session(&cookie)
        .send()
        .await;
    assert_eq!(restore_missing.status, StatusCode::NOT_FOUND);
    assert_eq!(restore_missing.error_code(), "not_found");

    // Text that is not an ID is treated as a missing record, not a crash.
    for path in [
        "/api/workflows/not-an-id",
        "/api/workflows/not-an-id/versions",
        "/api/workflows/not-an-id/export",
    ] {
        let response = app.call(Method::GET, path).session(&cookie).send().await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(response.error_code(), "not_found", "{path}");
    }
}

#[tokio::test]
async fn stale_revision_conflict_reports_the_current_revision() {
    let (app, cookie) = app().await;
    let created = create(&app, &cookie, manual_workflow("Draft")).await;
    let id = created["id"].as_str().unwrap();

    let saved = save(&app, &cookie, id, 1, manual_workflow("Draft 2")).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    assert_eq!(saved.json["revision"], json!(2));

    let stale = save(&app, &cookie, id, 1, manual_workflow("Draft 3")).await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.error_code(), "revision_conflict");
    let message = stale.json["error"]["message"].as_str().unwrap();
    assert!(message.contains("current revision is 2"), "{message}");

    // The first save is still the stored draft.
    let fetched = crate::helpers::read(&app, &cookie, id).await;
    assert_eq!(fetched.json["draft"]["name"], json!("Draft 2"));
    assert_eq!(fetched.json["revision"], json!(2));
}

#[tokio::test]
async fn publish_accepts_a_revision_check_and_reports_conflicts() {
    let (app, cookie) = app().await;
    let created = create(&app, &cookie, manual_workflow("Checked")).await;
    let id = created["id"].as_str().unwrap();

    let published = publish_with(
        &app,
        &cookie,
        id,
        json!({ "name": "v1", "description": "", "revision": 1 }),
    )
    .await;
    assert_eq!(published.status, StatusCode::OK, "{}", published.text);

    let stale = publish_with(
        &app,
        &cookie,
        id,
        json!({ "name": "v2", "description": "", "revision": 5 }),
    )
    .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.error_code(), "revision_conflict");
    let message = stale.json["error"]["message"].as_str().unwrap();
    assert!(message.contains("current revision is 1"), "{message}");
}

#[tokio::test]
async fn restore_checks_the_revision_and_the_version() {
    let (app, cookie) = app().await;
    let created = create(&app, &cookie, manual_workflow("One")).await;
    let id = created["id"].as_str().unwrap();
    let published = publish(&app, &cookie, id, "First").await;
    let version = published.json["id"].as_str().unwrap().to_owned();

    let saved = save(&app, &cookie, id, 1, manual_workflow("Two")).await;
    assert_eq!(saved.json["revision"], json!(2));

    let stale = app
        .call(
            Method::POST,
            &format!("/api/workflows/{id}/versions/{version}/restore"),
        )
        .session(&cookie)
        .json(json!({ "revision": 1 }))
        .send()
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.error_code(), "revision_conflict");
    let message = stale.json["error"]["message"].as_str().unwrap();
    assert!(message.contains("current revision is 2"), "{message}");

    let missing_version = app
        .call(
            Method::POST,
            &format!("/api/workflows/{id}/versions/{MISSING}/restore"),
        )
        .session(&cookie)
        .send()
        .await;
    assert_eq!(missing_version.status, StatusCode::NOT_FOUND);
    assert_eq!(missing_version.error_code(), "not_found");

    let bad_version = app
        .call(
            Method::POST,
            &format!("/api/workflows/{id}/versions/not-an-id/restore"),
        )
        .session(&cookie)
        .send()
        .await;
    assert_eq!(bad_version.status, StatusCode::NOT_FOUND);
    assert_eq!(bad_version.error_code(), "not_found");
}

#[tokio::test]
async fn list_rejects_invalid_query_values() {
    let (app, cookie) = app().await;
    for query in [
        "limit=0",
        "limit=201",
        "limit=many",
        "offset=-1",
        "offset=soon",
        "sort=size",
        "archived=perhaps",
    ] {
        let response = app
            .call(Method::GET, &format!("/api/workflows?{query}"))
            .session(&cookie)
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::BAD_REQUEST,
            "query {query}: {}",
            response.text
        );
        assert_eq!(response.error_code(), "malformed_request", "query {query}");
    }
}

#[tokio::test]
async fn validate_reports_problems_without_saving() {
    let (app, cookie) = app().await;

    let ok = app
        .call(Method::POST, "/api/workflows/validate")
        .session(&cookie)
        .json(json!({ "draft": manual_workflow("Valid") }))
        .send()
        .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.text);
    assert_eq!(ok.json["errors"], json!([]));
    assert_eq!(ok.json["warnings"], json!([]));

    let problems = app
        .call(Method::POST, "/api/workflows/validate")
        .session(&cookie)
        .json(json!({ "draft": incomplete_workflow() }))
        .send()
        .await;
    assert_eq!(problems.status, StatusCode::OK, "{}", problems.text);
    assert_eq!(problems.json["errors"].as_array().unwrap().len(), 2);

    let unparseable = app
        .call(Method::POST, "/api/workflows/validate")
        .session(&cookie)
        .json(json!({ "draft": { "format": 1, "extra": 1 } }))
        .send()
        .await;
    assert_eq!(unparseable.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(unparseable.error_code(), "validation_failed");

    let missing_body = app
        .call(Method::POST, "/api/workflows/validate")
        .session(&cookie)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(missing_body.status, StatusCode::BAD_REQUEST);
    assert_eq!(missing_body.error_code(), "malformed_request");

    // Validating never creates a workflow.
    let listed = app
        .call(Method::GET, "/api/workflows")
        .session(&cookie)
        .send()
        .await;
    assert_eq!(listed.json["total"], json!(0));
}
