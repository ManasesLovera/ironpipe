//! What a fire does.

use std::time::Duration;

use ironpipe_core::{AgentRole, AgentSchedule, AgentUpdate, store::AgentStore};

use crate::support::{TestApp, at, id, key, model, say, until};

const HOURLY: &str = "0 * * * *";

#[tokio::test]
async fn a_fire_stores_the_prompt_and_reply_under_the_schedule_session() {
    let server = model(vec![say("Done.")]).await;
    let mut app = TestApp::new().await;
    let credential = app.credential(&server).await;
    let agent = app
        .agent("Daily", &credential, HOURLY, "Write the report")
        .await;

    app.set_time(at(1, 0, 0));
    let messages = app.reply(&agent, at(1, 0, 0)).await;

    assert_eq!(app.last_fired(&agent).await, Some(at(1, 0, 0)));
    assert_eq!(app.keys(&agent).await, [key(&agent, at(1, 0, 0))]);
    assert_eq!(app.sessions(&agent).await[0].channel, "schedule");
    assert_eq!(messages[0].role, AgentRole::User);
    assert_eq!(messages[0].content, "Write the report");
    assert_eq!(messages[1].role, AgentRole::Assistant);
    assert_eq!(messages[1].content, "Done.");
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert!(String::from_utf8_lossy(&requests[0].body).contains("Write the report"));
    app.stop().await;
}

#[tokio::test]
async fn disabled_and_invalid_schedules_do_not_run() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let credential = app.credential(&server).await;
    let mut off = app.agent("Off", &credential, HOURLY, "off").await;
    off["schedule"]["enabled"] = false.into();
    let off = app.save(&off).await;
    // The API rejects these, so they are written to the store directly.
    let mut broken = Vec::new();
    for (name, cron) in [("Bad", "not a cron"), ("Never", "0 0 31 2 *")] {
        let created = app.agent(name, &credential, HOURLY, name).await;
        let stored = app.store.get_agent(id(&created)).await.unwrap().unwrap();
        let update = AgentUpdate {
            revision: stored.revision,
            name: stored.name,
            slug: stored.slug,
            description: stored.description,
            instructions: stored.instructions,
            model: stored.model,
            memory: stored.memory,
            web_search: stored.web_search,
            guardrails: stored.guardrails,
            budget: stored.budget,
            schedule: AgentSchedule {
                cron: cron.to_owned(),
                ..stored.schedule
            },
            channels: stored.channels,
            tools: stored.tools,
        };
        app.store
            .update_agent(stored.id, update, at(0, 0, 0))
            .await
            .unwrap();
        broken.push(created);
    }
    // Created last, so it is handled after the others in the same pass.
    let probe = app.agent("Probe", &credential, HOURLY, "probe").await;

    app.set_time(at(1, 0, 0));
    app.reply(&probe, at(1, 0, 0)).await;

    for agent in broken.iter().chain([&off]) {
        assert_eq!(app.last_fired(agent).await, None);
        assert!(app.sessions(agent).await.is_empty());
    }
    app.stop().await;
}

#[tokio::test]
async fn a_failing_turn_does_not_stop_later_runs() {
    let server = model(vec![
        wiremock::ResponseTemplate::new(400),
        say("Recovered."),
    ])
    .await;
    let mut app = TestApp::new().await;
    let credential = app.credential(&server).await;
    let agent = app.agent("Flaky", &credential, HOURLY, "try").await;

    app.set_time(at(1, 0, 0));
    let failed = app.reply(&agent, at(1, 0, 0)).await;
    assert!(failed[1].error.is_some());

    app.set_time(at(2, 0, 0));
    let messages = app.reply(&agent, at(2, 0, 0)).await;
    assert_eq!(messages[1].content, "Recovered.");
    assert_eq!(messages[1].error, None);
    app.stop().await;
}

#[tokio::test]
async fn a_slow_turn_delays_nothing_and_stopping_stores_its_end() {
    let slow = model(vec![say("late").set_delay(Duration::from_secs(60))]).await;
    let fast = model(vec![say("quick")]).await;
    let mut app = TestApp::new().await;
    let slow_key = app.credential(&slow).await;
    let fast_key = app.credential(&fast).await;
    let stuck = app.agent("Stuck", &slow_key, HOURLY, "wait").await;
    let quick = app.agent("Quick", &fast_key, HOURLY, "go").await;

    app.set_time(at(1, 0, 0));
    app.reply(&quick, at(1, 0, 0)).await;
    until("the slow model call", async || {
        (!slow.received_requests().await.unwrap().is_empty()).then_some(())
    })
    .await;
    // The time was saved before the turn, which has no reply yet.
    assert_eq!(app.last_fired(&stuck).await, Some(at(1, 0, 0)));

    app.stop().await;
    let messages = app.reply(&stuck, at(1, 0, 0)).await;
    assert!(messages[1].error.is_some());
}
