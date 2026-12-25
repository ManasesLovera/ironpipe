//! The whole life of a workflow: create, read, save, publish, restore, unpublish,
//! and archive.

use axum::http::{Method, StatusCode};
use serde_json::json;

use crate::helpers::{
    app, create, incomplete_workflow, manual_workflow, publish, publish_with, read, save,
    webhook_workflow,
};

#[tokio::test]
async fn workflow_life_cycle() {
    let (app, cookie) = app().await;

    // Create with an incomplete draft: allowed, with problems reported.
    let created = create(&app, &cookie, incomplete_workflow()).await;
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["revision"], json!(1));
    assert_eq!(created["published_version_id"], json!(null));
    assert_eq!(created["archived"], json!(false));
    assert!(created["created_at"].is_string());
    assert!(created["updated_at"].is_string());
    let errors = created["problems"]["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2, "{created}");
    assert!(errors.iter().any(|issue| issue["path"] == "name"));
    assert!(errors.iter().any(|issue| issue["path"] == "nodes"));
    assert_eq!(created["problems"]["warnings"], json!([]));

    // Read returns the same detail.
    let fetched = read(&app, &cookie, &id).await;
    assert_eq!(fetched.status, StatusCode::OK, "{}", fetched.text);
    assert_eq!(fetched.json["id"], json!(id));
    assert_eq!(fetched.json["draft"]["name"], json!(""));
    assert_eq!(
        fetched.json["problems"]["errors"].as_array().unwrap().len(),
        2
    );

    // Saving an incomplete draft still succeeds and increments the revision.
    let saved = save(&app, &cookie, &id, 1, incomplete_workflow()).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    assert_eq!(saved.json["revision"], json!(2));

    // Publishing is blocked until errors are fixed.
    let blocked = publish(&app, &cookie, &id, "First").await;
    assert_eq!(blocked.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(blocked.error_code(), "validation_failed");
    assert_eq!(
        blocked.json["error"]["message"],
        json!("The workflow has 2 problems.")
    );
    assert_eq!(blocked.json["error"]["issues"].as_array().unwrap().len(), 2);

    // Save a complete draft: problems disappear.
    let draft = manual_workflow("Reports");
    let saved = save(&app, &cookie, &id, 2, draft.clone()).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    assert_eq!(saved.json["revision"], json!(3));
    assert_eq!(saved.json["problems"]["errors"], json!([]));
    assert_eq!(saved.json["draft"]["name"], json!("Reports"));

    // Publish with a version name and description.
    let published = publish(&app, &cookie, &id, "First").await;
    assert_eq!(published.status, StatusCode::OK, "{}", published.text);
    let version_1 = published.json["id"].as_str().unwrap().to_owned();
    assert_eq!(published.json["workflow_id"], json!(id));
    assert_eq!(published.json["number"], json!(1));
    assert_eq!(published.json["name"], json!("First"));
    assert_eq!(published.json["description"], json!("A test version"));
    assert!(published.json["created_at"].is_string());

    let fetched = read(&app, &cookie, &id).await;
    assert_eq!(fetched.json["published_version_id"], json!(version_1));

    // Change the draft and publish a second version.
    let changed = manual_workflow("Reports v2");
    let saved = save(&app, &cookie, &id, 3, changed.clone()).await;
    assert_eq!(saved.json["revision"], json!(4));
    let published = publish(&app, &cookie, &id, "Second").await;
    assert_eq!(published.status, StatusCode::OK, "{}", published.text);
    let version_2 = published.json["id"].as_str().unwrap().to_owned();
    assert_eq!(published.json["number"], json!(2));

    // Version list: highest number first, with full definitions.
    let listed = app
        .call(Method::GET, &format!("/api/workflows/{id}/versions"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.text);
    let versions = listed.json.as_array().unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0]["id"], json!(version_2));
    assert_eq!(versions[0]["number"], json!(2));
    assert_eq!(versions[0]["name"], json!("Second"));
    assert_eq!(versions[0]["definition"]["name"], json!("Reports v2"));
    assert_eq!(versions[1]["id"], json!(version_1));
    assert_eq!(versions[1]["number"], json!(1));
    assert_eq!(versions[1]["definition"]["name"], json!("Reports"));

    // Restore the first version into the draft as a new revision.
    let restored = app
        .call(
            Method::POST,
            &format!("/api/workflows/{id}/versions/{version_1}/restore"),
        )
        .session(&cookie)
        .send()
        .await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.text);
    assert_eq!(restored.json["draft"]["name"], json!("Reports"));
    assert_eq!(restored.json["revision"], json!(5));
    assert_eq!(restored.json["problems"]["errors"], json!([]));
    // Restoring does not change what is published.
    assert_eq!(restored.json["published_version_id"], json!(version_2));

    // Unpublish keeps versions and clears the published mark.
    let unpublished = app
        .call(Method::POST, &format!("/api/workflows/{id}/unpublish"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(unpublished.status, StatusCode::NO_CONTENT);
    let fetched = read(&app, &cookie, &id).await;
    assert_eq!(fetched.json["published_version_id"], json!(null));
    let listed = app
        .call(Method::GET, &format!("/api/workflows/{id}/versions"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(listed.json.as_array().unwrap().len(), 2);

    // Archive hides the workflow from the default list.
    let archived = app
        .call(Method::DELETE, &format!("/api/workflows/{id}"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(archived.status, StatusCode::NO_CONTENT);
    let listed = app
        .call(Method::GET, "/api/workflows")
        .session(&cookie)
        .send()
        .await;
    assert_eq!(listed.json["total"], json!(0));
    let archived_list = app
        .call(Method::GET, "/api/workflows?archived=true")
        .session(&cookie)
        .send()
        .await;
    assert_eq!(archived_list.json["total"], json!(1));
    assert_eq!(archived_list.json["workflows"][0]["id"], json!(id));
    assert_eq!(archived_list.json["workflows"][0]["archived"], json!(true));
    assert_eq!(archived_list.json["workflows"][0]["name"], json!("Reports"));
}

#[tokio::test]
async fn archived_workflow_loses_its_active_triggers() {
    let (app, cookie) = app().await;

    let first = create(&app, &cookie, webhook_workflow("First", "shared-path")).await;
    let first_id = first["id"].as_str().unwrap();
    let published = publish(&app, &cookie, first_id, "Live").await;
    assert_eq!(published.status, StatusCode::OK, "{}", published.text);

    // Another workflow cannot publish the same path while the first is active.
    let second = create(&app, &cookie, webhook_workflow("Second", "shared-path")).await;
    let second_id = second["id"].as_str().unwrap();
    let conflict = publish(&app, &cookie, second_id, "Live").await;
    assert_eq!(conflict.status, StatusCode::CONFLICT);
    assert_eq!(conflict.error_code(), "path_conflict");

    // Archiving unpublishes it and removes its active triggers.
    let archived = app
        .call(Method::DELETE, &format!("/api/workflows/{first_id}"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(archived.status, StatusCode::NO_CONTENT);

    let fetched = read(&app, &cookie, first_id).await;
    assert_eq!(fetched.json["archived"], json!(true));
    assert_eq!(fetched.json["published_version_id"], json!(null));

    // The path is free again, so the second workflow publishes.
    let published = publish(&app, &cookie, second_id, "Live").await;
    assert_eq!(published.status, StatusCode::OK, "{}", published.text);

    // An archived workflow cannot be published again.
    let blocked = publish(&app, &cookie, first_id, "Live again").await;
    assert_eq!(blocked.status, StatusCode::CONFLICT);
    assert_eq!(blocked.error_code(), "conflict");
}

#[tokio::test]
async fn archiving_an_archived_or_missing_workflow() {
    let (app, cookie) = app().await;
    let created = create(&app, &cookie, manual_workflow("Once")).await;
    let id = created["id"].as_str().unwrap();

    let first = app
        .call(Method::DELETE, &format!("/api/workflows/{id}"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(first.status, StatusCode::NO_CONTENT);
    let again = app
        .call(Method::DELETE, &format!("/api/workflows/{id}"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(again.status, StatusCode::NO_CONTENT);

    let missing = app
        .call(
            Method::DELETE,
            "/api/workflows/0193a5e0-0000-7000-8000-000000000000",
        )
        .session(&cookie)
        .send()
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.error_code(), "not_found");
}

#[tokio::test]
async fn publish_conflicts_within_one_draft() {
    let (app, cookie) = app().await;
    let mut draft = webhook_workflow("Twins", "same-path");
    draft["nodes"].as_array_mut().unwrap().push(json!({
        "id": "hook_too",
        "type": "trigger.webhook",
        "type_version": 1,
        "name": "Second hook",
        "position": { "x": 0.0, "y": 200.0 },
        "params": {
            "path": "same-path",
            "method": "POST",
            "authentication": "none",
            "response_mode": "immediate",
        },
    }));
    let created = create(&app, &cookie, draft).await;
    let id = created["id"].as_str().unwrap();
    let response = publish(&app, &cookie, id, "Twins v1").await;
    assert_eq!(response.status, StatusCode::CONFLICT);
    assert_eq!(response.error_code(), "path_conflict");
}

#[tokio::test]
async fn publish_rejects_empty_and_long_names() {
    let (app, cookie) = app().await;
    let created = create(&app, &cookie, manual_workflow("Names")).await;
    let id = created["id"].as_str().unwrap();

    let empty = publish_with(&app, &cookie, id, json!({ "name": "  " })).await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(empty.error_code(), "validation_failed");
    assert_eq!(empty.json["error"]["issues"][0]["path"], json!("name"));

    let long = "x".repeat(101);
    let long = publish_with(&app, &cookie, id, json!({ "name": long })).await;
    assert_eq!(long.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(long.json["error"]["issues"][0]["path"], json!("name"));

    // Nothing was published by the rejected attempts.
    let listed = app
        .call(Method::GET, &format!("/api/workflows/{id}/versions"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(listed.json, json!([]));
}
