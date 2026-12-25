use axum::http::{Method, StatusCode};
use ironpipe_core::store::VariableStore;
use serde_json::json;

use crate::support::{TestApp, TestResponse};

async fn get_variables(app: &TestApp, cookie: &str) -> TestResponse {
    app.call(Method::GET, "/api/variables")
        .cookie(cookie)
        .send()
        .await
}

async fn put_variables(app: &TestApp, cookie: &str, body: serde_json::Value) -> TestResponse {
    app.call(Method::PUT, "/api/variables")
        .session(cookie)
        .json(body)
        .send()
        .await
}

#[tokio::test]
async fn variables_start_empty_and_are_replaced_as_a_set() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let empty = get_variables(&app, &cookie).await;
    assert_eq!(empty.status, StatusCode::OK, "{}", empty.text);
    assert_eq!(empty.json, json!({}));

    let saved = put_variables(
        &app,
        &cookie,
        json!({ "support_email": "help@example.com", "plan": "pro" }),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    assert_eq!(
        saved.json,
        json!({ "support_email": "help@example.com", "plan": "pro" })
    );

    let read = get_variables(&app, &cookie).await;
    assert_eq!(
        read.json,
        json!({ "support_email": "help@example.com", "plan": "pro" })
    );
    assert_eq!(
        app.store.get_variable("support_email").await.unwrap(),
        Some(json!("help@example.com"))
    );

    // Replacing the set removes keys that are no longer sent.
    let replaced = put_variables(&app, &cookie, json!({ "plan": "team" })).await;
    assert_eq!(replaced.status, StatusCode::OK, "{}", replaced.text);
    assert_eq!(replaced.json, json!({ "plan": "team" }));
    assert_eq!(app.store.list_variables().await.unwrap().len(), 1);
    assert_eq!(
        get_variables(&app, &cookie).await.json,
        json!({ "plan": "team" })
    );

    // An empty object clears them all.
    let cleared = put_variables(&app, &cookie, json!({})).await;
    assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.text);
    assert_eq!(cleared.json, json!({}));
    assert_eq!(get_variables(&app, &cookie).await.json, json!({}));
}

#[tokio::test]
async fn invalid_variables_are_rejected_without_a_partial_save() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let seeded = put_variables(&app, &cookie, json!({ "keep": "old" })).await;
    assert_eq!(seeded.status, StatusCode::OK, "{}", seeded.text);

    let invalid = [
        json!({ "keep": "new", "": "value" }),
        json!({ "keep": "new", " ": "value" }),
        json!({ "keep": "new", "bad key": "value" }),
        json!({ "keep": "new", " padded ": "value" }),
    ];
    for body in invalid {
        let response = put_variables(&app, &cookie, body.clone()).await;
        assert_eq!(
            response.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}: {}",
            response.text
        );
        assert_eq!(response.error_code(), "validation_failed", "{body}");
        assert!(!response.issue_paths().is_empty(), "{body}");
        let read = get_variables(&app, &cookie).await;
        assert_eq!(read.json, json!({ "keep": "old" }), "{body}");
        assert_eq!(
            app.store.get_variable("keep").await.unwrap(),
            Some(json!("old")),
            "{body}"
        );
    }

    // Values must be text.
    let wrong_type = put_variables(&app, &cookie, json!({ "keep": 7 })).await;
    assert_eq!(
        wrong_type.status,
        StatusCode::BAD_REQUEST,
        "{}",
        wrong_type.text
    );
    assert_eq!(wrong_type.error_code(), "malformed_request");
    assert_eq!(
        get_variables(&app, &cookie).await.json,
        json!({ "keep": "old" })
    );
}

#[tokio::test]
async fn variables_requests_need_auth_and_an_origin_for_writes() {
    let app = TestApp::new().await;
    let anonymous = app.get("/api/variables").await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let cookie = app.setup().await;
    let no_origin = app
        .call(Method::PUT, "/api/variables")
        .cookie(&cookie)
        .json(json!({ "a": "b" }))
        .send()
        .await;
    assert_eq!(no_origin.status, StatusCode::FORBIDDEN);
    assert_eq!(no_origin.error_code(), "origin_mismatch");
    assert_eq!(get_variables(&app, &cookie).await.json, json!({}));
}
