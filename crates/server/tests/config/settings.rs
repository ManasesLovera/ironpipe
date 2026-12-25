use axum::http::{Method, StatusCode};
use ironpipe_core::store::SettingsStore;
use serde_json::{Value, json};

use crate::support::{TestApp, TestResponse};

fn valid_settings() -> Value {
    json!({
        "timezone": "UTC",
        "run_retention_days": 30,
        "public_url": "http://localhost:7878",
        "max_concurrent_runs": 20,
    })
}

async fn get_settings(app: &TestApp, cookie: &str) -> TestResponse {
    app.call(Method::GET, "/api/settings")
        .cookie(cookie)
        .send()
        .await
}

async fn put_settings(app: &TestApp, cookie: &str, body: Value) -> TestResponse {
    app.call(Method::PUT, "/api/settings")
        .session(cookie)
        .json(body)
        .send()
        .await
}

fn without_settings_info(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.remove("data_dir");
        object.remove("database_bytes");
    }
    value
}

#[tokio::test]
async fn settings_start_from_the_config_and_round_trip() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let defaults = get_settings(&app, &cookie).await;
    assert_eq!(defaults.status, StatusCode::OK, "{}", defaults.text);
    assert!(defaults.json["data_dir"].is_string());
    assert_eq!(
        without_settings_info(defaults.json.clone()),
        valid_settings()
    );

    let saved = put_settings(
        &app,
        &cookie,
        json!({
            "timezone": "America/Santo_Domingo",
            "run_retention_days": 7,
            "public_url": "https://ironpipe.example.com/",
            "max_concurrent_runs": 5,
        }),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    assert_eq!(
        without_settings_info(saved.json.clone()),
        json!({
            "timezone": "America/Santo_Domingo",
            "run_retention_days": 7,
            "public_url": "https://ironpipe.example.com",
            "max_concurrent_runs": 5,
            "restart_required": ["public_url", "max_concurrent_runs"],
        })
    );

    let read = get_settings(&app, &cookie).await;
    assert_eq!(
        without_settings_info(read.json.clone()),
        json!({
            "timezone": "America/Santo_Domingo",
            "run_retention_days": 7,
            "public_url": "https://ironpipe.example.com",
            "max_concurrent_runs": 5,
        })
    );

    // The timezone takes effect at once for the signed-in owner.
    let me = app
        .call(Method::GET, "/api/me")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(me.json["timezone"], json!("America/Santo_Domingo"));

    // The values are stored with their JSON types.
    assert_eq!(
        app.store.get_setting("timezone").await.unwrap(),
        Some(json!("America/Santo_Domingo"))
    );
    assert_eq!(
        app.store.get_setting("run_retention_days").await.unwrap(),
        Some(json!(7))
    );
    assert_eq!(
        app.store.get_setting("public_url").await.unwrap(),
        Some(json!("https://ironpipe.example.com"))
    );
    assert_eq!(
        app.store.get_setting("max_concurrent_runs").await.unwrap(),
        Some(json!(5))
    );
}

#[tokio::test]
async fn restart_required_names_only_changed_restart_settings() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    // Unchanged values need no restart.
    let saved = put_settings(&app, &cookie, valid_settings()).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    assert_eq!(saved.json["restart_required"], json!([]));

    // Timezone and retention apply immediately.
    let saved = put_settings(
        &app,
        &cookie,
        json!({
            "timezone": "Europe/Madrid",
            "run_retention_days": 14,
            "public_url": "http://localhost:7878",
            "max_concurrent_runs": 20,
        }),
    )
    .await;
    assert_eq!(saved.json["restart_required"], json!([]));
    assert_eq!(
        get_settings(&app, &cookie).await.json["timezone"],
        json!("Europe/Madrid")
    );

    // Concurrency needs a restart.
    let saved = put_settings(
        &app,
        &cookie,
        json!({
            "timezone": "Europe/Madrid",
            "run_retention_days": 14,
            "public_url": "http://localhost:7878",
            "max_concurrent_runs": 8,
        }),
    )
    .await;
    assert_eq!(
        saved.json["restart_required"],
        json!(["max_concurrent_runs"])
    );

    // The public URL needs a restart.
    let saved = put_settings(
        &app,
        &cookie,
        json!({
            "timezone": "Europe/Madrid",
            "run_retention_days": 14,
            "public_url": "https://ironpipe.example.com",
            "max_concurrent_runs": 8,
        }),
    )
    .await;
    assert_eq!(saved.json["restart_required"], json!(["public_url"]));

    // Repeating the saved values needs no restart again.
    let saved = put_settings(
        &app,
        &cookie,
        json!({
            "timezone": "Europe/Madrid",
            "run_retention_days": 14,
            "public_url": "https://ironpipe.example.com",
            "max_concurrent_runs": 8,
        }),
    )
    .await;
    assert_eq!(saved.json["restart_required"], json!([]));
}

#[tokio::test]
async fn boundary_values_are_accepted() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    for (retention, concurrency) in [(1, 1), (3650, 1000)] {
        let saved = put_settings(
            &app,
            &cookie,
            json!({
                "timezone": "UTC",
                "run_retention_days": retention,
                "public_url": "http://localhost:7878",
                "max_concurrent_runs": concurrency,
            }),
        )
        .await;
        assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
        assert_eq!(saved.json["run_retention_days"], json!(retention));
        assert_eq!(saved.json["max_concurrent_runs"], json!(concurrency));
    }
}

#[tokio::test]
async fn invalid_settings_are_rejected_without_a_partial_save() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let baseline = get_settings(&app, &cookie).await.json;

    // One request with several invalid fields and a valid timezone change: nothing is
    // saved, including the valid timezone.
    let rejected = put_settings(
        &app,
        &cookie,
        json!({
            "timezone": "Asia/Tokyo",
            "run_retention_days": 0,
            "public_url": "ftp://example.com",
            "max_concurrent_runs": 0,
        }),
    )
    .await;
    assert_eq!(
        rejected.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        rejected.text
    );
    assert_eq!(rejected.error_code(), "validation_failed");
    let paths = rejected.issue_paths();
    for path in ["run_retention_days", "public_url", "max_concurrent_runs"] {
        assert!(paths.iter().any(|p| p == path), "{path}: {paths:?}");
    }
    assert!(!paths.iter().any(|p| p == "timezone"), "{paths:?}");
    assert_eq!(get_settings(&app, &cookie).await.json, baseline);
    assert_eq!(
        app.store.get_setting("timezone").await.unwrap(),
        Some(json!("UTC"))
    );
    assert_eq!(
        app.store.get_setting("run_retention_days").await.unwrap(),
        None
    );
    assert_eq!(app.store.get_setting("public_url").await.unwrap(), None);
    assert_eq!(
        app.store.get_setting("max_concurrent_runs").await.unwrap(),
        None
    );

    let cases: Vec<(&str, &str)> = vec![
        (
            r#"{"timezone":"Mars/Olympus","run_retention_days":9,"public_url":"https://new.example.com","max_concurrent_runs":9}"#,
            "timezone",
        ),
        (
            r#"{"timezone":"UTC","run_retention_days":0,"public_url":"https://new.example.com","max_concurrent_runs":9}"#,
            "run_retention_days",
        ),
        (
            r#"{"timezone":"UTC","run_retention_days":3651,"public_url":"https://new.example.com","max_concurrent_runs":9}"#,
            "run_retention_days",
        ),
        (
            r#"{"timezone":"UTC","run_retention_days":9,"public_url":"","max_concurrent_runs":9}"#,
            "public_url",
        ),
        (
            r#"{"timezone":"UTC","run_retention_days":9,"public_url":"not a url","max_concurrent_runs":9}"#,
            "public_url",
        ),
        (
            r#"{"timezone":"UTC","run_retention_days":9,"public_url":"ftp://example.com","max_concurrent_runs":9}"#,
            "public_url",
        ),
        (
            r#"{"timezone":"UTC","run_retention_days":9,"public_url":"http://user:pass@example.com","max_concurrent_runs":9}"#,
            "public_url",
        ),
        (
            r#"{"timezone":"UTC","run_retention_days":9,"public_url":"http://example.com/path","max_concurrent_runs":9}"#,
            "public_url",
        ),
        (
            r#"{"timezone":"UTC","run_retention_days":9,"public_url":"http://example.com/?q=1","max_concurrent_runs":9}"#,
            "public_url",
        ),
        (
            r#"{"timezone":"UTC","run_retention_days":9,"public_url":"https://new.example.com","max_concurrent_runs":0}"#,
            "max_concurrent_runs",
        ),
        (
            r#"{"timezone":"UTC","run_retention_days":9,"public_url":"https://new.example.com","max_concurrent_runs":1001}"#,
            "max_concurrent_runs",
        ),
    ];
    for (raw, path) in cases {
        let body: Value = serde_json::from_str(raw).unwrap();
        let response = put_settings(&app, &cookie, body).await;
        assert_eq!(
            response.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{path}: {}",
            response.text
        );
        assert!(
            response.issue_paths().iter().any(|p| p == path),
            "{path}: {}",
            response.text
        );
        assert_eq!(get_settings(&app, &cookie).await.json, baseline, "{path}");
        assert_eq!(
            app.store.get_setting("public_url").await.unwrap(),
            None,
            "{path}"
        );
        assert_eq!(
            app.store.get_setting("max_concurrent_runs").await.unwrap(),
            None,
            "{path}"
        );
    }
}

#[tokio::test]
async fn settings_requests_need_a_body_of_the_right_shape_and_auth() {
    let app = TestApp::new().await;
    let anonymous = app.get("/api/settings").await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let cookie = app.setup().await;
    for body in [
        json!({ "timezone": "UTC" }),
        json!({
            "timezone": "UTC",
            "run_retention_days": "thirty",
            "public_url": "http://localhost:7878",
            "max_concurrent_runs": 20,
        }),
    ] {
        let response = put_settings(&app, &cookie, body).await;
        assert_eq!(
            response.status,
            StatusCode::BAD_REQUEST,
            "{}",
            response.text
        );
        assert_eq!(response.error_code(), "malformed_request");
    }

    // Cookie writes without a matching Origin are refused before validation.
    let no_origin = app
        .call(Method::PUT, "/api/settings")
        .cookie(&cookie)
        .json(valid_settings())
        .send()
        .await;
    assert_eq!(no_origin.status, StatusCode::FORBIDDEN);
    assert_eq!(no_origin.error_code(), "origin_mismatch");
    assert_eq!(
        without_settings_info(get_settings(&app, &cookie).await.json),
        valid_settings()
    );
}
