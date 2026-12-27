//! Stops, downtime, and the on-time grace.

use crate::support::{TestApp, at, key, model, say};

const HOURLY: &str = "0 * * * *";

#[tokio::test]
async fn missed_times_are_skipped_and_the_next_one_runs() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let credential = app.credential(&server).await;
    let agent = app.agent("Hourly", &credential, HOURLY, "go").await;

    app.restart_at(at(5, 30, 0)).await;
    app.wait_fired(&agent, at(5, 0, 0)).await;
    app.set_time(at(6, 0, 0));
    app.reply(&agent, at(6, 0, 0)).await;

    assert_eq!(app.keys(&agent).await, [key(&agent, at(6, 0, 0))]);
    app.stop().await;
}

#[tokio::test]
async fn a_fire_is_on_time_for_sixty_seconds() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let credential = app.credential(&server).await;
    let agent = app.agent("Hourly", &credential, HOURLY, "go").await;

    app.restart_at(at(1, 1, 0)).await;
    app.reply(&agent, at(1, 0, 0)).await;

    app.restart_at(at(2, 1, 1)).await;
    app.wait_fired(&agent, at(2, 0, 0)).await;
    app.set_time(at(3, 0, 0));
    app.reply(&agent, at(3, 0, 0)).await;

    assert_eq!(
        app.keys(&agent).await,
        [key(&agent, at(1, 0, 0)), key(&agent, at(3, 0, 0))]
    );
    app.stop().await;
}

#[tokio::test]
async fn a_restart_does_not_repeat_a_fire() {
    let server = model(vec![say("ok")]).await;
    let mut app = TestApp::new().await;
    let credential = app.credential(&server).await;
    let agent = app.agent("Hourly", &credential, HOURLY, "go").await;
    app.set_time(at(1, 0, 0));
    app.reply(&agent, at(1, 0, 0)).await;

    app.restart_at(at(1, 0, 0)).await;
    app.set_time(at(2, 0, 0));
    app.reply(&agent, at(2, 0, 0)).await;

    // A repeat would add a second pair of messages or a third model call.
    assert_eq!(app.reply(&agent, at(1, 0, 0)).await.len(), 2);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    app.stop().await;
}
