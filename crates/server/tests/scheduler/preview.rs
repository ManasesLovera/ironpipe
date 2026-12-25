//! Tests for `POST /api/schedules/preview`.

use axum::http::{Method, StatusCode};
use chrono::{DateTime, TimeZone as _, Utc};
use serde_json::{Value, json};

use crate::support::{TestApp, TestResponse};

fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .unwrap()
}

async fn preview(app: &TestApp, cookie: &str, body: Value) -> TestResponse {
    app.call(Method::POST, "/api/schedules/preview")
        .session(cookie)
        .json(body)
        .send()
        .await
}

fn next_times(response: &TestResponse) -> Vec<DateTime<Utc>> {
    response.json["next"]
        .as_array()
        .expect("next array")
        .iter()
        .map(|value| {
            value
                .as_str()
                .expect("timestamp string")
                .parse::<DateTime<Utc>>()
                .expect("valid RFC 3339 timestamp")
        })
        .collect()
}

#[tokio::test]
async fn preview_lists_next_runs_in_the_workflow_timezone() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let response = preview(
        &app,
        &cookie,
        json!({
            "cron": "0 9 * * *",
            "timezone": "America/New_York",
            "count": 3,
        }),
    )
    .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    assert_eq!(
        next_times(&response),
        vec![
            utc(2026, 1, 1, 14, 0, 0),
            utc(2026, 1, 2, 14, 0, 0),
            utc(2026, 1, 3, 14, 0, 0),
        ]
    );
}

#[tokio::test]
async fn preview_defaults_to_five_runs_in_the_workspace_timezone() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let response = preview(&app, &cookie, json!({ "cron": "0 * * * *" })).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    assert_eq!(
        next_times(&response),
        (1..=5)
            .map(|hour| utc(2026, 1, 1, hour, 0, 0))
            .collect::<Vec<_>>()
    );

    // An explicit timezone is trimmed.
    let response = preview(
        &app,
        &cookie,
        json!({ "cron": "0 * * * *", "timezone": " UTC ", "count": 1 }),
    )
    .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    assert_eq!(next_times(&response), vec![utc(2026, 1, 1, 1, 0, 0)]);
}

#[tokio::test]
async fn preview_handles_daylight_saving_and_leap_days() {
    let app = TestApp::new().await;
    let _ = app.setup().await;

    // Spring forward: 02:30 does not exist on 2026-03-08 in New York.
    app.fake.set(utc(2026, 3, 8, 0, 0, 0));
    let cookie = app.login("correct horse battery").await;
    let response = preview(
        &app,
        &cookie,
        json!({ "cron": "30 2 * * *", "timezone": "America/New_York", "count": 2 }),
    )
    .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    assert_eq!(
        next_times(&response),
        vec![utc(2026, 3, 8, 7, 0, 0), utc(2026, 3, 9, 6, 30, 0)]
    );

    // Fall back: 01:30 happens twice on 2026-11-01, and runs once.
    app.fake.set(utc(2026, 11, 1, 0, 0, 0));
    let cookie = app.login("correct horse battery").await;
    let response = preview(
        &app,
        &cookie,
        json!({ "cron": "30 1 * * *", "timezone": "America/New_York", "count": 2 }),
    )
    .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    assert_eq!(
        next_times(&response),
        vec![utc(2026, 11, 1, 5, 30, 0), utc(2026, 11, 2, 6, 30, 0)]
    );

    // Leap days only.
    app.fake.set(utc(2026, 1, 1, 0, 0, 0));
    let cookie = app.login("correct horse battery").await;
    let response = preview(
        &app,
        &cookie,
        json!({ "cron": "0 12 29 2 *", "timezone": "UTC", "count": 3 }),
    )
    .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    assert_eq!(
        next_times(&response),
        vec![
            utc(2028, 2, 29, 12, 0, 0),
            utc(2032, 2, 29, 12, 0, 0),
            utc(2036, 2, 29, 12, 0, 0),
        ]
    );
}

#[tokio::test]
async fn preview_rejects_bad_input_and_requires_sign_in() {
    let app = TestApp::new().await;
    let cookie = app.setup().await;

    let bad_cron = preview(
        &app,
        &cookie,
        json!({ "cron": "0 9 * *", "timezone": "UTC" }),
    )
    .await;
    assert_eq!(bad_cron.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad_cron.error_code(), "validation_failed");
    assert_eq!(bad_cron.issue_paths(), ["cron"]);
    assert!(
        bad_cron.json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("five-field"),
        "{}",
        bad_cron.text
    );

    let bad_value = preview(
        &app,
        &cookie,
        json!({ "cron": "61 * * * *", "timezone": "UTC" }),
    )
    .await;
    assert_eq!(bad_value.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad_value.issue_paths(), ["cron"]);

    let empty_cron = preview(&app, &cookie, json!({ "timezone": "UTC" })).await;
    assert_eq!(empty_cron.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(empty_cron.issue_paths(), ["cron"]);

    let bad_zone = preview(
        &app,
        &cookie,
        json!({ "cron": "0 9 * * *", "timezone": "Mars/Phobos" }),
    )
    .await;
    assert_eq!(bad_zone.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad_zone.issue_paths(), ["timezone"]);

    for count in [0, 51] {
        let bad_count = preview(
            &app,
            &cookie,
            json!({ "cron": "0 9 * * *", "timezone": "UTC", "count": count }),
        )
        .await;
        assert_eq!(bad_count.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(bad_count.issue_paths(), ["count"]);
    }

    let anonymous = app
        .call(Method::POST, "/api/schedules/preview")
        .json(json!({ "cron": "0 9 * * *", "timezone": "UTC" }))
        .send()
        .await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.error_code(), "unauthenticated");
}
