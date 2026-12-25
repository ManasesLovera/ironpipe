//! Two saves at the same revision: exactly one wins.

use axum::http::{Method, StatusCode};
use serde_json::json;

use crate::helpers::{app, create, manual_workflow, save};
use crate::support::{TEST_KEY, TestApp};

async fn two_saves(app: &TestApp, cookie: &str) {
    let created = create(app, cookie, manual_workflow("Base")).await;
    let id = created["id"].as_str().unwrap().to_owned();

    let (first, second) = tokio::join!(
        save(app, cookie, &id, 1, manual_workflow("Tab one")),
        save(app, cookie, &id, 1, manual_workflow("Tab two")),
    );

    let mut statuses = vec![first.status, second.status];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);

    let (winner, loser) = if first.status == StatusCode::OK {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(loser.error_code(), "revision_conflict");
    let message = loser.json["error"]["message"].as_str().unwrap();
    assert!(message.contains("current revision is 2"), "{message}");
    assert_eq!(winner.json["revision"], json!(2));

    let winner_name = winner.json["draft"]["name"].clone();
    let fetched = crate::helpers::read(app, cookie, &id).await;
    assert_eq!(fetched.json["revision"], json!(2));
    assert_eq!(fetched.json["draft"]["name"], winner_name);

    // A retry with the current revision succeeds.
    let retry = save(app, cookie, &id, 2, manual_workflow("Merged")).await;
    assert_eq!(retry.status, StatusCode::OK, "{}", retry.text);
    assert_eq!(retry.json["revision"], json!(3));
}

#[tokio::test]
async fn concurrent_saves_give_one_success_and_one_conflict() {
    let (app, cookie) = app().await;
    two_saves(&app, &cookie).await;
}

#[tokio::test]
async fn concurrent_saves_conflict_on_sqlite_too() {
    let app = TestApp::sqlite(ironpipe_server::ConfigOverrides::default(), Some(TEST_KEY))
        .await
        .unwrap();
    let cookie = app.setup().await;
    two_saves(&app, &cookie).await;
}

#[tokio::test]
async fn restore_and_save_share_one_revision_chain() {
    let (app, cookie) = app().await;
    let created = create(&app, &cookie, manual_workflow("Original")).await;
    let id = created["id"].as_str().unwrap().to_owned();
    let published = crate::helpers::publish(&app, &cookie, &id, "v1").await;
    let version = published.json["id"].as_str().unwrap().to_owned();
    let saved = save(&app, &cookie, &id, 1, manual_workflow("Edited")).await;
    assert_eq!(saved.json["revision"], json!(2));

    let (restore, save_race) = tokio::join!(
        app.call(
            Method::POST,
            &format!("/api/workflows/{id}/versions/{version}/restore"),
        )
        .session(&cookie)
        .json(json!({ "revision": 2 }))
        .send(),
        save(&app, &cookie, &id, 2, manual_workflow("Tab edit")),
    );
    let mut statuses = vec![restore.status, save_race.status];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    let loser = if restore.status == StatusCode::CONFLICT {
        restore
    } else {
        save_race
    };
    assert_eq!(loser.error_code(), "revision_conflict");
}
