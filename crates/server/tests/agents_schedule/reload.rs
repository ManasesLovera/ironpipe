//! Changes apply without a restart.

use crate::support::{TestApp, at, key, model, say, until};

#[tokio::test]
async fn edits_disabling_and_deletion_apply() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let credential = app.credential(&server).await;
    let mut edited = app.agent("Edited", &credential, "0 5 * * *", "old").await;
    let mut disabled = app.agent("Disabled", &credential, "0 * * * *", "a").await;
    let deleted = app.agent("Deleted", &credential, "0 * * * *", "b").await;

    edited["schedule"] =
        serde_json::json!({ "enabled": true, "cron": "0 1 * * *", "prompt": "new" });
    app.save(&edited).await;
    disabled["schedule"]["enabled"] = false.into();
    app.save(&disabled).await;
    app.delete(&deleted).await;
    let probe = app.agent("Probe", &credential, "0 * * * *", "probe").await;

    app.set_time(at(1, 0, 0));
    let messages = app.reply(&edited, at(1, 0, 0)).await;
    app.reply(&probe, at(1, 0, 0)).await;

    assert_eq!(messages[0].content, "new");
    assert!(app.sessions(&disabled).await.is_empty());
    assert_eq!(app.last_fired(&disabled).await, None);
    // Only the edited agent and the probe called the model.
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    app.stop().await;
}

#[tokio::test]
async fn an_unrelated_edit_near_a_fire_time_keeps_it() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let credential = app.credential(&server).await;
    let mut agent = app.agent("Named", &credential, "0 * * * *", "go").await;
    until("the first sleep", async || {
        app.clock
            .deadlines
            .lock()
            .unwrap()
            .contains(&at(0, 1, 0))
            .then_some(())
    })
    .await;

    // Saved half a minute after the fire time, without the scheduler waking first.
    app.set_time(at(1, 0, 30));
    agent["description"] = "changed".into();
    app.save(&agent).await;

    app.reply(&agent, at(1, 0, 0)).await;
    assert_eq!(app.keys(&agent).await, [key(&agent, at(1, 0, 0))]);
    app.stop().await;
}

#[tokio::test]
async fn times_follow_the_workspace_timezone_and_its_changes() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let credential = app.credential(&server).await;
    let agent = app.agent("Morning", &credential, "0 9 * * *", "go").await;
    let slept = async |deadline| {
        until("a sleep", async || {
            app.clock
                .deadlines
                .lock()
                .unwrap()
                .contains(&deadline)
                .then_some(())
        })
        .await;
    };
    slept(at(0, 1, 0)).await;

    // No notice is sent: the periodic wake picks the new timezone up.
    app.set_timezone("America/New_York").await;
    app.set_time(at(0, 1, 0));
    slept(at(0, 2, 0)).await;

    // 09:00 in New York is 14:00 UTC, so nothing is due at 09:00 UTC.
    app.set_time(at(14, 0, 0));
    app.reply(&agent, at(14, 0, 0)).await;
    assert_eq!(app.keys(&agent).await, [key(&agent, at(14, 0, 0))]);
    app.stop().await;
}
