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

async fn pump_offset(
    app: &TestApp,
    clock: &FakeClock,
    credential_id: &str,
    bot_id: &str,
    expected: i64,
) {
    for _ in 0..500 {
        if offset(app, credential_id, bot_id).await == Some(expected) {
            return;
        }
        advance_and_yield(clock).await;
    }
    panic!("the saved offset did not reach {expected} while the clock moved forward");
}

async fn offset(app: &TestApp, credential_id: &str, bot_id: &str) -> Option<i64> {
    app.get_setting(&format!("telegram.offset.{credential_id}.{bot_id}"))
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
    pump_offset(&app, &app.clock, &credential, "100001", 101).await;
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
    pump_offset(&app, &app.clock, &credential, "100001", 102).await;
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
    assert_eq!(offset(&app, &credential, "100002").await, Some(101));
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
    pump_offset(&app, &app.clock, &credential, "100003", 201).await;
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
    assert_eq!(offset(&app, &credential, "100003").await, Some(201));

    // New messages continue from the resumed position.
    mock.push_updates(token, vec![update(201, 5, "/start")]);
    pump_runs(&app, &app.clock, 2).await;
    pump_offset(&app, &app.clock, &credential, "100003", 202).await;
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
    pump_offset(&app, &app.clock, &credential, "100004", 301).await;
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
    assert_eq!(offset(&app, &credential, "100005").await, None);

    // After the increasing delay the poller recovers on its own.
    mock.push_updates(token, vec![update(10, 10, "hi")]);
    tokio::task::yield_now().await;
    assert_eq!(mock.calls(token).len(), 1);
    app.clock.advance(Duration::from_secs(1));
    pump_runs(&app, &app.clock, 1).await;
    pump_offset(&app, &app.clock, &credential, "100005", 11).await;
    assert!(mock.calls(token).len() >= 2);
    assert_eq!(app.runs().await.len(), 1);
    assert!(!logs.text().contains(token));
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

    // Both pollers wait, retry, and deliver once the conflict is gone.
    mock.push_updates(webhook_token, vec![update(600, 10, "hook")]);
    mock.push_updates(poller_token, vec![update(700, 10, "poll")]);
    tokio::task::yield_now().await;
    assert_eq!(mock.calls(webhook_token).len(), 1);
    assert_eq!(mock.calls(poller_token).len(), 1);
    app.clock.advance(Duration::from_secs(1));
    pump_runs(&app, &app.clock, 2).await;
    pump_offset(&app, &app.clock, &webhook_credential, "100006", 601).await;
    pump_offset(&app, &app.clock, &poller_credential, "100007", 701).await;
    assert_eq!(app.runs().await.len(), 2);
    assert!(!logs.text().contains(webhook_token));
    assert!(!logs.text().contains(poller_token));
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

#[tokio::test]
async fn credential_token_edit_rotates_the_poller_and_keeps_the_bot_offset() {
    let logs = logs();
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mock = MockTelegram::start().await;
    app.set_setting("telegram.api_base", json!(mock.uri()))
        .await;
    let old_token = "100010:SECRET_old";
    let new_token = "100010:SECRET_new";
    mock.add_bot(old_token);
    mock.add_bot(new_token);
    mock.push_updates(old_token, vec![update(10, 5, "first")]);
    let credential = app.create_bot_credential(&cookie, old_token).await;
    let workflow = app
        .create_workflow(&cookie, trigger_workflow("Chat", &credential, "", ""))
        .await;
    app.publish(&cookie, &workflow, "v1").await;
    let running = run_server(app.state.clone()).await;
    pump_runs(&app, &app.clock, 1).await;
    pump_offset(&app, &app.clock, &credential, "100010", 11).await;

    app.update_bot_credential(&cookie, &credential, new_token)
        .await;
    mock.push_updates(new_token, vec![update(11, 5, "second")]);
    app.clock.advance(Duration::from_secs(30));
    pump_runs(&app, &app.clock, 2).await;
    pump_offset(&app, &app.clock, &credential, "100010", 12).await;

    let new_calls = mock.calls(new_token);
    assert_eq!(
        new_calls[0].offset,
        Some(11),
        "the rotated token must keep the same bot's offset: {new_calls:?}"
    );
    let old_calls = mock.calls(old_token).len();
    for _ in 0..5 {
        app.clock.advance(Duration::from_millis(200));
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(
        mock.calls(old_token).len(),
        old_calls,
        "the old token kept polling after the credential edit"
    );
    let runs = app.runs().await;
    assert_eq!(runs.len(), 2);
    for run in &runs {
        let state = app.store.load_run(run.id).await.unwrap().unwrap();
        assert_eq!(state.run.run.input[0].json["session"], "telegram:5");
    }
    assert!(!logs.text().contains(old_token));
    assert!(!logs.text().contains(new_token));
    running.stop().await;
}

#[tokio::test]
async fn deleted_credentials_stop_their_pollers_on_the_next_reconcile() {
    let logs = logs();
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mock = MockTelegram::start().await;
    app.set_setting("telegram.api_base", json!(mock.uri()))
        .await;
    let token = "100011:SECRET_delete";
    mock.add_bot(token);
    let credential = app.create_bot_credential(&cookie, token).await;
    let workflow = app
        .create_workflow(&cookie, trigger_workflow("Chat", &credential, "", ""))
        .await;
    app.publish(&cookie, &workflow, "v1").await;
    let running = run_server(app.state.clone()).await;
    wait_calls(&mock, token, 1).await;

    app.delete_bot_credential(&cookie, &credential).await;
    app.clock.advance(Duration::from_secs(30));
    logs.wait_for("does not exist; its poller was stopped")
        .await;
    logs.wait_for(&credential).await;
    let calls = mock.calls(token).len();
    mock.push_updates(token, vec![update(20, 5, "hi")]);
    for _ in 0..10 {
        app.clock.advance(Duration::from_millis(200));
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(
        mock.calls(token).len(),
        calls,
        "the deleted credential kept polling"
    );
    assert!(app.runs().await.is_empty());
    assert!(!logs.text().contains(token));
    running.stop().await;
}

#[tokio::test]
async fn switching_a_credential_to_another_bot_resets_offset_and_dedupe() {
    let logs = logs();
    let app = TestApp::new().await;
    let cookie = app.setup().await;
    let mock = MockTelegram::start().await;
    app.set_setting("telegram.api_base", json!(mock.uri()))
        .await;
    let first_token = "200001:SECRET_bot1";
    let second_token = "200002:SECRET_bot2";
    mock.add_bot(first_token);
    mock.add_bot(second_token);
    mock.push_updates(first_token, vec![update(50, 10, "one")]);
    let credential = app.create_bot_credential(&cookie, first_token).await;
    let workflow = app
        .create_workflow(&cookie, trigger_workflow("Chat", &credential, "", ""))
        .await;
    app.publish(&cookie, &workflow, "v1").await;
    let running = run_server(app.state.clone()).await;
    pump_runs(&app, &app.clock, 1).await;
    pump_offset(&app, &app.clock, &credential, "200001", 51).await;

    app.update_bot_credential(&cookie, &credential, second_token)
        .await;
    // The new bot may use any update IDs, including one equal to the old bot's.
    mock.push_updates(second_token, vec![update(50, 10, "two")]);
    app.clock.advance(Duration::from_secs(30));
    pump_runs(&app, &app.clock, 2).await;
    pump_offset(&app, &app.clock, &credential, "200002", 51).await;

    let calls = mock.calls(second_token);
    assert_eq!(
        calls[0].offset, None,
        "the new bot must start without the old bot's offset: {calls:?}"
    );
    assert_eq!(app.runs().await.len(), 2);
    assert_eq!(offset(&app, &credential, "200001").await, Some(51));
    assert_eq!(offset(&app, &credential, "200002").await, Some(51));
    assert!(!logs.text().contains(first_token));
    assert!(!logs.text().contains(second_token));
    running.stop().await;
}
