//! Duplicate, export, and import.

use std::collections::BTreeSet;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::helpers::{
    app, create, credentialed_workflow, publish, webhook_paths, webhook_workflow,
};

fn webhook_path(draft: &Value) -> String {
    webhook_paths(draft)
        .into_iter()
        .find(|(id, _)| id == "hook")
        .map(|(_, path)| path)
        .unwrap()
}

async fn export(app: &crate::support::TestApp, cookie: &str, id: &str) -> Value {
    let response = app
        .call(Method::GET, &format!("/api/workflows/{id}/export"))
        .session(cookie)
        .send()
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    response.json
}

async fn import(app: &crate::support::TestApp, cookie: &str, file: Value) -> Value {
    let response = app
        .call(Method::POST, "/api/workflows/import")
        .session(cookie)
        .json(file)
        .send()
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text);
    response.json
}

#[tokio::test]
async fn duplicate_copies_the_draft_and_replaces_trigger_paths() {
    let (app, cookie) = app().await;
    let source = create(&app, &cookie, webhook_workflow("Orders", "orders-path")).await;
    let source_id = source["id"].as_str().unwrap().to_owned();
    let published = publish(&app, &cookie, &source_id, "Orders v1").await;
    assert_eq!(published.status, StatusCode::OK, "{}", published.text);

    let response = app
        .call(
            Method::POST,
            &format!("/api/workflows/{source_id}/duplicate"),
        )
        .session(&cookie)
        .send()
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text);
    let copy = &response.json;
    let copy_id = copy["id"].as_str().unwrap().to_owned();
    assert_ne!(copy_id, source_id);
    assert_eq!(copy["draft"]["name"], json!("Orders copy"));
    assert_eq!(copy["revision"], json!(1));
    assert_eq!(copy["archived"], json!(false));
    assert_eq!(copy["published_version_id"], json!(null));
    assert_eq!(copy["problems"]["errors"], json!([]));

    let new_path = webhook_path(&copy["draft"]);
    assert_ne!(new_path, "orders-path", "{copy}");
    assert!(!new_path.is_empty());
    assert_eq!(copy["draft"]["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(copy["draft"]["edges"], source["draft"]["edges"]);

    // The source keeps its path and remains published.
    let fetched = crate::helpers::read(&app, &cookie, &source_id).await;
    assert_eq!(webhook_path(&fetched.json["draft"]), "orders-path");

    // Both can be published at once because the copy has a fresh path.
    let published_copy = publish(&app, &cookie, &copy_id, "Copy v1").await;
    assert_eq!(
        published_copy.status,
        StatusCode::OK,
        "{}",
        published_copy.text
    );
}

#[tokio::test]
async fn export_lists_required_credential_types_without_credentials() {
    let (app, cookie) = app().await;
    let created = create(
        &app,
        &cookie,
        credentialed_workflow("Secret keeper", "secret-path"),
    )
    .await;
    let id = created["id"].as_str().unwrap();

    let exported = export(&app, &cookie, id).await;
    let keys: BTreeSet<&str> = exported
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let expected: BTreeSet<&str> = [
        "format",
        "name",
        "settings",
        "nodes",
        "edges",
        "required_credential_types",
    ]
    .into_iter()
    .collect();
    assert_eq!(keys, expected, "{exported}");
    assert_eq!(
        exported["required_credential_types"],
        json!(["basic", "telegram"])
    );
    // Only credential IDs travel in the file.
    assert_eq!(
        exported["nodes"][0]["params"]["auth_credential"],
        json!("cred-basic-1")
    );
    assert_eq!(
        exported["nodes"][1]["params"]["credential"],
        json!("cred-telegram-1")
    );
    // No workflow record metadata is exported.
    for hidden in [
        "id",
        "revision",
        "published_version_id",
        "archived",
        "problems",
    ] {
        assert!(
            exported.get(hidden).is_none(),
            "{hidden} leaked into export"
        );
    }
    let text = serde_json::to_string(&exported).unwrap();
    assert!(!text.contains("password"), "secret field leaked: {text}");
    assert!(!text.contains("token"), "secret field leaked: {text}");
}

#[tokio::test]
async fn export_ignores_hidden_credential_fields() {
    let (app, cookie) = app().await;
    let mut draft = webhook_workflow("Hidden", "hidden-path");
    // Pre-filled credential while authentication is "none": the field is hidden.
    draft["nodes"][0]["params"]["auth_credential"] = json!("cred-left-over");
    let created = create(&app, &cookie, draft).await;
    let id = created["id"].as_str().unwrap();

    let exported = export(&app, &cookie, id).await;
    assert_eq!(exported["required_credential_types"], json!([]));
}

#[tokio::test]
async fn export_import_publish_round_trip_replaces_used_paths() {
    let (app, cookie) = app().await;

    let original = create(
        &app,
        &cookie,
        credentialed_workflow("Round trip", "shared-path"),
    )
    .await;
    let original_id = original["id"].as_str().unwrap().to_owned();
    let published = publish(&app, &cookie, &original_id, "Original v1").await;
    assert_eq!(published.status, StatusCode::OK, "{}", published.text);

    let file = export(&app, &cookie, &original_id).await;
    assert_eq!(
        file["required_credential_types"],
        json!(["basic", "telegram"])
    );

    // Importing the file creates a new draft with the same problems reported as none.
    let imported = import(&app, &cookie, file.clone()).await;
    assert_eq!(
        imported["required_credential_types"],
        json!(["basic", "telegram"])
    );
    let imported_workflow = &imported["workflow"];
    let imported_id = imported_workflow["id"].as_str().unwrap().to_owned();
    assert_ne!(imported_id, original_id);
    assert_eq!(imported_workflow["revision"], json!(1));
    assert_eq!(imported_workflow["published_version_id"], json!(null));
    assert_eq!(imported_workflow["problems"]["errors"], json!([]));
    let imported_path = webhook_path(&imported_workflow["draft"]);
    assert_ne!(imported_path, "shared-path");
    assert!(!imported_path.is_empty());

    // After connecting credentials, the imported workflow publishes.
    let published = publish(&app, &cookie, &imported_id, "Imported v1").await;
    assert_eq!(published.status, StatusCode::OK, "{}", published.text);
    assert_eq!(published.json["number"], json!(1));

    // A second import also gets its own path and can be published.
    let second = import(&app, &cookie, file.clone()).await;
    let second_id = second["workflow"]["id"].as_str().unwrap().to_owned();
    let second_path = webhook_path(&second["workflow"]["draft"]);
    assert_ne!(second_path, "shared-path", "{second}");
    assert_ne!(second_path, imported_path, "{second}");
    let published = publish(&app, &cookie, &second_id, "Imported v2").await;
    assert_eq!(published.status, StatusCode::OK, "{}", published.text);

    // Exporting the imported workflow exports its replaced path.
    let re_exported = export(&app, &cookie, &imported_id).await;
    assert_eq!(webhook_path(&re_exported), imported_path);
}

#[tokio::test]
async fn import_keeps_a_path_that_is_not_used() {
    let (app, cookie) = app().await;
    let imported = import(&app, &cookie, webhook_workflow("Fresh", "fresh-path")).await;
    assert_eq!(imported["required_credential_types"], json!([]));
    assert_eq!(webhook_path(&imported["workflow"]["draft"]), "fresh-path");

    // A file exported without the extra field is also accepted.
    let mut plain = webhook_workflow("Plain", "plain-path");
    plain
        .as_object_mut()
        .unwrap()
        .remove("required_credential_types");
    let imported = import(&app, &cookie, plain).await;
    assert_eq!(webhook_path(&imported["workflow"]["draft"]), "plain-path");
}

#[tokio::test]
async fn import_rejects_bad_files() {
    let (app, cookie) = app().await;

    let wrong_format = app
        .call(Method::POST, "/api/workflows/import")
        .session(&cookie)
        .json(json!({ "format": 2, "name": "Future", "nodes": [], "edges": [] }))
        .send()
        .await;
    assert_eq!(wrong_format.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(wrong_format.error_code(), "validation_failed");
    assert_eq!(
        wrong_format.json["error"]["issues"][0]["path"],
        json!("format")
    );

    let not_a_workflow = app
        .call(Method::POST, "/api/workflows/import")
        .session(&cookie)
        .json(json!([1, 2, 3]))
        .send()
        .await;
    assert_eq!(not_a_workflow.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(not_a_workflow.error_code(), "validation_failed");
    assert_eq!(
        not_a_workflow.json["error"]["issues"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let unknown_field = app
        .call(Method::POST, "/api/workflows/import")
        .session(&cookie)
        .json(json!({ "format": 1, "name": "X", "nodes": [], "edges": [], "extra": 1 }))
        .send()
        .await;
    assert_eq!(unknown_field.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(unknown_field.error_code(), "validation_failed");

    // None of the rejected files created a workflow.
    let listed = app
        .call(Method::GET, "/api/workflows")
        .session(&cookie)
        .send()
        .await;
    assert_eq!(listed.json["total"], json!(0));
}
