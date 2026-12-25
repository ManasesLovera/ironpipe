use std::collections::BTreeSet;
use std::time::Duration;

use ironpipe_core::RunMode;
use ironpipe_core::store::RunStore;
use ironpipe_core::testkit::FakeClock;
use serde_json::{Value, json};

use crate::support::{
    MockTelegram, TestApp, logs, ok_updates, run_server, trigger_workflow, update,
};

async fn advance_and_yield(clock: &FakeClock) {
    clock.advance(Duration::from_millis(100));
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
}

async fn pump_runs(app: &TestApp, clock: &FakeClock, count: usize) {
    for _ in 0..500 {
        if app.runs().await.len() >= count {
            return;
        }
        advance_and_yield(clock).await;
    }
    panic!("runs did not reach {count} while the clock moved forward");
}

async fn pump_offset(app: &TestApp, clock: &FakeClock, credential_id: &str, expected: i64) {
    for _ in 0..500 {
        if offset(app, credential_id).await == Some(expected) {
            return;
        }
        advance_and_yield(clock).await;
    }
    panic!("the saved offset did not reach {expected} while the clock moved forward");
}

async fn offset(app: &TestApp, credential_id: &str) -> Option<i64> {
    app.get_setting(&format!("telegram.offset.{credential_id}"))
        .await
        .and_then(|value| value.as_i64())
}

async fn wait_calls(mock: &MockTelegram, token: &str, count: usize) {
    tokio::time::timeout(Duration::from_secs(5), mock.wait_for_calls(token, count))
        .await
        .expect("the mock Telegram server received the requests");
}

#[tokio::test]
async fn one_poller_delivers_every_matching_workflow_with_a_stable_session() {
    let logs = logs();
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mock = MockTelegram::start().await;
    app.set_setting("telegram.api_base", json!(mock.uri()))
        .await;
    let token = "100001:SECRET_one";
    mock.add_bot(token);
    let credential = app.create_bot_credential(&cookie, token).await;

    let chat_only = app
        .create_workflow(&cookie, trigger_workflow("Chat", &credential, "10", ""))
        .await;
    app.publish(&cookie, &chat_only, "v1").await;
    let command_only = app
        .create_workflow(
            &cookie,
            trigger_workflow("Commands", &credential, "", "/start"),
        )
        .await;
    app.publish(&cookie, &command_only, "v1").await;
    let other_chat = app
        .create_workflow(
            &cookie,
            trigger_workflow("Other chat", &credential, "999", ""),
        )
        .await;
    app.publish(&cookie, &other_chat, "v1").await;

    mock.push_updates(token, vec![update(100, 10, "/start now")]);
    let running = run_server(app.state.clone()).await;

    pump_runs(&app, &app.clock, 2).await;
    pump_offset(&app, &app.clock, &credential, 101).await;
    wait_calls(&mock, token, 2).await;

    let runs = app.runs().await;
    assert_eq!(runs.len(), 2, "{runs:?}");
    let workflows: BTreeSet<String> = runs.iter().map(|run| run.workflow_id.to_string()).collect();
    assert_eq!(
        workflows,
        BTreeSet::from([chat_only.clone(), command_only.clone()])
    );
    for run in &runs {
        assert_eq!(run.mode, RunMode::Published);
        assert_eq!(run.trigger_node, "bot");
        let state = app.store.load_run(run.id).await.unwrap().unwrap();
        let input = &state.run.run.input[0];
        assert_eq!(input.json["session"], "telegram:10");
        assert_eq!(input.json["chat_id"], 10);
        assert_eq!(input.json["text"], "/start now");
        assert_eq!(input.json["command"], "start");
        assert_eq!(input.json["command_args"], "now");
        assert_eq!(input.json["is_command"], true);
    }

    // One poller for the credential, so only one offset-less request and then the
    // saved position.
    let calls = mock.calls(token);
    assert_eq!(calls[0].offset, None);
    assert_eq!(
        calls.iter().filter(|call| call.offset.is_none()).count(),
        1,
        "{calls:?}"
    );
    assert_eq!(calls[1].offset, Some(101));

    // Plain text from the allowed chat matches the chat-only workflow, not the
    // command filter.
    mock.push_updates(token, vec![update(101, 10, "hello")]);
    pump_runs(&app, &app.clock, 3).await;
    pump_offset(&app, &app.clock, &credential, 102).await;
    let runs = app.runs().await;
    assert_eq!(runs.len(), 3);
    let latest = runs
        .iter()
        .find(|run| run.workflow_id.to_string() == chat_only)
        .unwrap();
    assert_eq!(
        runs.iter()
            .filter(|run| run.workflow_id.to_string() == chat_only)
            .count(),
        2
    );
    let state = app.store.load_run(latest.id).await.unwrap().unwrap();
    assert_eq!(state.run.run.input[0].json["session"], "telegram:10");
    assert_eq!(state.run.run.input[0].json["is_command"], false);
    assert!(!logs.text().contains(token));
    running.stop().await;
}

#[tokio::test]
async fn duplicate_updates_do_not_start_duplicate_runs() {
    let logs = logs();
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mock = MockTelegram::start().await;
    app.set_setting("telegram.api_base", json!(mock.uri()))
        .await;
    let token = "100002:SECRET_duplicate";
    mock.add_bot(token);
    let credential = app.create_bot_credential(&cookie, token).await;
    let workflow = app
        .create_workflow(&cookie, trigger_workflow("Chat", &credential, "", ""))
        .await;
    app.publish(&cookie, &workflow, "v1").await;

    // The same update is returned in two batches, as after a lost acknowledgement.
    mock.script(token, 200, ok_updates(vec![update(100, 10, "hi")]));
    mock.script(token, 200, ok_updates(vec![update(100, 10, "hi")]));
    mock.push_updates(token, vec![update(100, 10, "hi")]);
    let running = run_server(app.state.clone()).await;

    wait_calls(&mock, token, 3).await;
    let runs = app.runs().await;
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(offset(&app, &credential).await, Some(101));
    let calls = mock.calls(token);
    assert_eq!(calls[0].offset, None);
    assert_eq!(calls[1].offset, Some(101));
    assert_eq!(calls[2].offset, Some(101));
    assert!(!logs.text().contains(token));
    running.stop().await;
}

#[tokio::test]
async fn restart_resumes_from_the_saved_offset_and_ignores_redelivery() {
    let logs = logs();
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mock = MockTelegram::start().await;
    app.set_setting("telegram.api_base", json!(mock.uri()))
        .await;
    let token = "100003:SECRET_restart";
    mock.add_bot(token);
    let credential = app.create_bot_credential(&cookie, token).await;
    let workflow = app
        .create_workflow(&cookie, trigger_workflow("Chat", &credential, "", ""))
        .await;
    app.publish(&cookie, &workflow, "v1").await;
    mock.push_updates(token, vec![update(200, 5, "/start")]);

    let running = run_server(app.state.clone()).await;
    pump_runs(&app, &app.clock, 1).await;
    pump_offset(&app, &app.clock, &credential, 201).await;
    running.stop().await;
    let before = mock.calls(token).len();
    assert!(
        mock.calls(token)
            .iter()
            .all(|call| call.offset.is_none() || call.offset == Some(201))
    );

    // After a restart the bot redelivers the processed update once, then no more.
    mock.script(token, 200, ok_updates(vec![update(200, 5, "/start")]));
    let state = app.reopen_state().await;
    let running = run_server(state).await;
    wait_calls(&mock, token, before + 2).await;
    let calls = mock.calls(token);
    assert_eq!(calls[before].offset, Some(201), "{calls:?}");
    assert_eq!(app.runs().await.len(), 1);
    assert_eq!(offset(&app, &credential).await, Some(201));

    // New messages continue from the resumed position.
    mock.push_updates(token, vec![update(201, 5, "/start")]);
    pump_runs(&app, &app.clock, 2).await;
    pump_offset(&app, &app.clock, &credential, 202).await;
    let runs = app.runs().await;
    assert_eq!(runs.len(), 2);
    for run in &runs {
        let state = app.store.load_run(run.id).await.unwrap().unwrap();
        assert_eq!(state.run.run.input[0].json["session"], "telegram:5");
    }
    assert!(!logs.text().contains(token));
    running.stop().await;
}

#[tokio::test]
async fn rate_limits_wait_before_retrying() {
    let logs = logs();
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mock = MockTelegram::start().await;
    app.set_setting("telegram.api_base", json!(mock.uri()))
        .await;
    let token = "100004:SECRET_ratelimit";
    mock.add_bot(token);
    let credential = app.create_bot_credential(&cookie, token).await;
    let workflow = app
        .create_workflow(&cookie, trigger_workflow("Chat", &credential, "", ""))
        .await;
    app.publish(&cookie, &workflow, "v1").await;
    mock.script(
        token,
        429,
        json!({
            "ok": false,
            "error_code": 429,
            "description": "Too Many Requests: retry after 5",
            "parameters": { "retry_after": 5 }
        }),
    );
    mock.push_updates(token, vec![update(300, 10, "hi")]);
    let running = run_server(app.state.clone()).await;

    wait_calls(&mock, token, 1).await;
    logs.wait_for("Telegram is rate limiting this bot").await;
    logs.wait_for(&credential).await;
    tokio::task::yield_now().await;
    assert_eq!(
        mock.calls(token).len(),
        1,
        "the poller retried before the wait"
    );
    assert!(app.runs().await.is_empty());

    app.clock.advance(Duration::from_secs(5));
    pump_runs(&app, &app.clock, 1).await;
    pump_offset(&app, &app.clock, &credential, 301).await;
    let calls = mock.calls(token);
    assert_eq!(calls[1].offset, None, "{calls:?}");
    assert_eq!(app.runs().await[0].trigger_node, "bot");
    assert!(!logs.text().contains(token));
    running.stop().await;
}

#[tokio::test]
async fn wrong_tokens_log_a_clear_error_without_the_token() {
    let logs = logs();
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mock = MockTelegram::start().await;
    app.set_setting("telegram.api_base", json!(mock.uri()))
        .await;
    let token = "100005:WRONG_SECRET_token";
    mock.add_bot(token);
    mock.script(
        token,
        401,
        json!({ "ok": false, "error_code": 401, "description": "Unauthorized" }),
    );
    let credential = app.create_bot_credential(&cookie, token).await;
    let workflow = app
        .create_workflow(&cookie, trigger_workflow("Chat", &credential, "", ""))
        .await;
    app.publish(&cookie, &workflow, "v1").await;
    let running = run_server(app.state.clone()).await;

    logs.wait_for("Telegram rejected the bot token").await;
    logs.wait_for(&credential).await;
    wait_calls(&mock, token, 1).await;
    let text = logs.text();
    assert!(!text.contains(token), "the token leaked into logs:\n{text}");
    assert!(!text.contains("bot100005"), "a request URL leaked:\n{text}");
    assert!(app.runs().await.is_empty());
    assert_eq!(offset(&app, &credential).await, None);
    running.stop().await;
}

#[tokio::test]
async fn webhook_and_second_poller_conflicts_are_explained() {
    let logs = logs();
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mock = MockTelegram::start().await;
    app.set_setting("telegram.api_base", json!(mock.uri()))
        .await;

    let webhook_token = "100006:SECRET_webhook";
    mock.add_bot(webhook_token);
    mock.script(
        webhook_token,
        409,
        json!({
            "ok": false,
            "error_code": 409,
            "description": "Conflict: can't use getUpdates method while webhook is active; use deleteWebhook to remove it"
        }),
    );
    let webhook_credential = app.create_bot_credential(&cookie, webhook_token).await;
    let workflow = app
        .create_workflow(
            &cookie,
            trigger_workflow("Webhook", &webhook_credential, "", ""),
        )
        .await;
    app.publish(&cookie, &workflow, "v1").await;

    let poller_token = "100007:SECRET_otherpoller";
    mock.add_bot(poller_token);
    mock.script(
        poller_token,
        409,
        json!({
            "ok": false,
            "error_code": 409,
            "description": "Conflict: terminated by other getUpdates request; make sure that only one bot instance is running"
        }),
    );
    let poller_credential = app.create_bot_credential(&cookie, poller_token).await;
    let workflow = app
        .create_workflow(
            &cookie,
            trigger_workflow("Poller", &poller_credential, "", ""),
        )
        .await;
    app.publish(&cookie, &workflow, "v1").await;

    let running = run_server(app.state.clone()).await;
    logs.wait_for("already has a webhook set").await;
    logs.wait_for("already polling this bot").await;
    logs.wait_for(&webhook_credential).await;
    logs.wait_for(&poller_credential).await;
    wait_calls(&mock, webhook_token, 1).await;
    wait_calls(&mock, poller_token, 1).await;
    let text = logs.text();
    assert!(!text.contains(webhook_token), "{text}");
    assert!(!text.contains(poller_token), "{text}");
    assert!(!text.contains("bot100006"), "{text}");
    assert!(!text.contains("bot100007"), "{text}");
    assert!(app.runs().await.is_empty());
    running.stop().await;
}

#[tokio::test]
async fn unpublishing_the_last_workflow_stops_the_poller() {
    let logs = logs();
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mock = MockTelegram::start().await;
    app.set_setting("telegram.api_base", json!(mock.uri()))
        .await;
    let token = "100008:SECRET_unpublish";
    mock.add_bot(token);
    let credential = app.create_bot_credential(&cookie, token).await;
    let first = app
        .create_workflow(&cookie, trigger_workflow("First", &credential, "", ""))
        .await;
    app.publish(&cookie, &first, "v1").await;
    let second = app
        .create_workflow(&cookie, trigger_workflow("Second", &credential, "", ""))
        .await;
    app.publish(&cookie, &second, "v1").await;
    let running = run_server(app.state.clone()).await;
    wait_calls(&mock, token, 1).await;

    // Unpublishing one workflow keeps the shared poller delivering to the other.
    app.unpublish(&cookie, &first).await;
    mock.push_updates(token, vec![update(400, 10, "hi")]);
    pump_runs(&app, &app.clock, 1).await;
    let runs = app.runs().await;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].workflow_id.to_string(), second);

    // Unpublishing the last workflow stops the poller.
    app.unpublish(&cookie, &second).await;
    for _ in 0..20 {
        app.clock.advance(Duration::from_millis(200));
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }
    let calls = mock.calls(token).len();
    mock.push_updates(token, vec![update(401, 10, "again")]);
    for _ in 0..10 {
        app.clock.advance(Duration::from_millis(200));
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(
        mock.calls(token).len(),
        calls,
        "the poller kept polling after the last workflow was unpublished"
    );
    assert_eq!(app.runs().await.len(), 1);
    assert!(!logs.text().contains(token));
    running.stop().await;
}

#[tokio::test]
async fn archived_workflows_also_stop_receiving_messages() {
    let logs = logs();
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mock = MockTelegram::start().await;
    app.set_setting("telegram.api_base", json!(mock.uri()))
        .await;
    let token = "100009:SECRET_archive";
    mock.add_bot(token);
    let credential = app.create_bot_credential(&cookie, token).await;
    let workflow = app
        .create_workflow(&cookie, trigger_workflow("Chat", &credential, "", ""))
        .await;
    app.publish(&cookie, &workflow, "v1").await;
    let running = run_server(app.state.clone()).await;
    wait_calls(&mock, token, 1).await;

    let response = app
        .call(
            axum::http::Method::DELETE,
            &format!("/api/workflows/{workflow}"),
        )
        .session(&cookie)
        .send()
        .await;
    assert_eq!(response.status, axum::http::StatusCode::NO_CONTENT);
    let _: Value = response.json;
    for _ in 0..20 {
        app.clock.advance(Duration::from_millis(200));
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }
    let calls = mock.calls(token).len();
    mock.push_updates(token, vec![update(500, 10, "hi")]);
    for _ in 0..10 {
        app.clock.advance(Duration::from_millis(200));
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(mock.calls(token).len(), calls);
    assert!(app.runs().await.is_empty());
    assert!(!logs.text().contains(token));
    running.stop().await;
}
