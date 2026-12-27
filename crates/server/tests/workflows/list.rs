//! Listing workflows: search, sort, paging, and the archived filter.

use std::collections::BTreeSet;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::helpers::{app, create, manual_workflow, save};
use crate::support::TestApp;

async fn list(app: &TestApp, cookie: &str, query: &str) -> Value {
    let path = if query.is_empty() {
        "/api/workflows".to_owned()
    } else {
        format!("/api/workflows?{query}")
    };
    let response = app.call(Method::GET, &path).session(cookie).send().await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    response.json
}

fn names(page: &Value) -> Vec<String> {
    page["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn list_sorts_searches_and_pages() {
    let (app, cookie) = app().await;

    let beta = create(&app, &cookie, manual_workflow("Beta")).await;
    app.clock.advance(Duration::from_secs(60));
    create(&app, &cookie, manual_workflow("alpha")).await;
    app.clock.advance(Duration::from_secs(60));
    create(&app, &cookie, manual_workflow("Gamma")).await;

    // Default order: most recently updated first.
    let page = list(&app, &cookie, "").await;
    assert_eq!(page["total"], json!(3));
    assert_eq!(names(&page), ["Gamma", "alpha", "Beta"]);
    let summary = &page["workflows"][0];
    let keys: BTreeSet<&str> = summary
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let expected: BTreeSet<&str> = [
        "id",
        "name",
        "revision",
        "published_version_id",
        "archived",
        "created_at",
        "updated_at",
        "last_run",
    ]
    .into_iter()
    .collect();
    assert_eq!(keys, expected, "{summary}");
    assert!(summary.get("draft").is_none());

    // Created order matches here because nothing was saved yet.
    let page = list(&app, &cookie, "sort=created").await;
    assert_eq!(names(&page), ["Gamma", "alpha", "Beta"]);

    // Saving Beta moves it to the top of the updated order.
    app.clock.advance(Duration::from_secs(60));
    let beta_id = beta["id"].as_str().unwrap();
    let saved = save(&app, &cookie, beta_id, 1, manual_workflow("Beta 2")).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    let page = list(&app, &cookie, "").await;
    assert_eq!(names(&page), ["Beta 2", "Gamma", "alpha"]);
    // Created order still puts Beta last.
    let page = list(&app, &cookie, "sort=created").await;
    assert_eq!(names(&page), ["Gamma", "alpha", "Beta 2"]);

    // Name order ignores ASCII case.
    let page = list(&app, &cookie, "sort=name").await;
    assert_eq!(names(&page), ["alpha", "Beta 2", "Gamma"]);

    // Search ignores ASCII case and matches anywhere in the name.
    let page = list(&app, &cookie, "search=ALP").await;
    assert_eq!(page["total"], json!(1));
    assert_eq!(names(&page), ["alpha"]);
    let page = list(&app, &cookie, "search=et").await;
    assert_eq!(names(&page), ["Beta 2"]);
    let page = list(&app, &cookie, "search=missing").await;
    assert_eq!(page["total"], json!(0));
    assert_eq!(page["workflows"], json!([]));
    // Empty values from the client mean no filter.
    let page = list(&app, &cookie, "search=&sort=&offset=&limit=").await;
    assert_eq!(page["total"], json!(3));
}

#[tokio::test]
async fn list_shows_the_latest_run() {
    let (app, cookie) = app().await;
    let workflow = create(&app, &cookie, manual_workflow("Runs")).await;
    let page = list(&app, &cookie, "").await;
    assert_eq!(page["workflows"][0]["last_run"], Value::Null);

    let path = format!("/api/workflows/{}/run", workflow["id"].as_str().unwrap());
    let started = app
        .call(Method::POST, &path)
        .session(&cookie)
        .json(json!({}))
        .send()
        .await;
    assert_eq!(started.status, StatusCode::ACCEPTED, "{}", started.text);
    let run_id = started.json["run_id"].as_str().unwrap();
    let run = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let run = app
                .call(Method::GET, &format!("/api/runs/{run_id}"))
                .session(&cookie)
                .send()
                .await
                .json;
            if !run["ended_at"].is_null() {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run ends");

    assert!(run["started_at"].is_string(), "{run}");
    let page = list(&app, &cookie, "").await;
    assert_eq!(
        page["workflows"][0]["last_run"],
        json!({ "id": run_id, "status": "success", "started_at": run["started_at"] })
    );
}

#[tokio::test]
async fn list_search_treats_like_wildcards_as_text() {
    let (app, cookie) = app().await;
    create(&app, &cookie, manual_workflow("100% done")).await;
    app.clock.advance(Duration::from_secs(60));
    create(&app, &cookie, manual_workflow("1000 things")).await;

    let page = list(&app, &cookie, "search=%25").await;
    assert_eq!(names(&page), ["100% done"]);
    let page = list(&app, &cookie, "search=_").await;
    assert_eq!(page["total"], json!(0));
}

#[tokio::test]
async fn list_pages_with_limit_and_offset() {
    let (app, cookie) = app().await;
    for number in 1..=5 {
        create(&app, &cookie, manual_workflow(&format!("Page {number}"))).await;
        app.clock.advance(Duration::from_secs(60));
    }

    let first = list(&app, &cookie, "limit=2").await;
    assert_eq!(first["total"], json!(5));
    assert_eq!(names(&first), ["Page 5", "Page 4"]);

    let second = list(&app, &cookie, "limit=2&offset=2").await;
    assert_eq!(second["total"], json!(5));
    assert_eq!(names(&second), ["Page 3", "Page 2"]);

    let last = list(&app, &cookie, "limit=2&offset=4").await;
    assert_eq!(names(&last), ["Page 1"]);

    let beyond = list(&app, &cookie, "limit=2&offset=10").await;
    assert_eq!(beyond["total"], json!(5));
    assert_eq!(beyond["workflows"], json!([]));

    let default = list(&app, &cookie, "").await;
    assert_eq!(default["workflows"].as_array().unwrap().len(), 5);
    let largest = list(&app, &cookie, "limit=200").await;
    assert_eq!(largest["workflows"].as_array().unwrap().len(), 5);
}

#[tokio::test]
async fn list_separates_archived_workflows() {
    let (app, cookie) = app().await;
    let active = create(&app, &cookie, manual_workflow("Active")).await;
    app.clock.advance(Duration::from_secs(60));
    let archived = create(&app, &cookie, manual_workflow("Hidden")).await;
    let archived_id = archived["id"].as_str().unwrap();

    let response = app
        .call(Method::DELETE, &format!("/api/workflows/{archived_id}"))
        .session(&cookie)
        .send()
        .await;
    assert_eq!(response.status, StatusCode::NO_CONTENT);

    let page = list(&app, &cookie, "").await;
    assert_eq!(names(&page), ["Active"]);
    assert_eq!(page["total"], json!(1));

    let page = list(&app, &cookie, "archived=true").await;
    assert_eq!(names(&page), ["Hidden"]);
    assert_eq!(page["total"], json!(1));
    assert_eq!(page["workflows"][0]["archived"], json!(true));
    assert_ne!(page["workflows"][0]["id"], active["id"]);
}
