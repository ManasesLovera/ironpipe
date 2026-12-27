use std::time::Duration;

use ironpipe_ai::agent::{TurnErrorKind, TurnEvent};
use serde_json::json;
use wiremock::ResponseTemplate;

use crate::support::*;

#[tokio::test]
async fn the_primary_answers_streaming_with_usage_and_stores_both_messages() {
    let primary = server(vec![sse(&[
        delta(json!({ "content": "Hel" })),
        delta(json!({ "content": "lo" })),
        usage(7, 2),
    ])])
    .await;
    let spare = server(vec![]).await;
    let mut fixture = Fixture::with_model(&primary);
    let fallback = fixture.choice(&spare.uri());
    fixture.agent.model.fallbacks.push(fallback);
    fixture.agent.instructions = "Be brief.".into();

    let outcome = fixture.run("Hi").await.unwrap();

    assert_eq!(outcome.text, "Hello");
    assert_eq!(outcome.model.as_deref(), Some("test-model"));
    assert_eq!((outcome.usage.tokens_in, outcome.usage.tokens_out), (7, 2));
    assert_eq!(
        *fixture.events.lock().unwrap(),
        [TurnEvent::Text("Hel".into()), TurnEvent::Text("lo".into())]
    );
    let stored = fixture.stored().await;
    assert_eq!(stored, outcome.messages);
    assert_eq!(stored[0].content, "Hi");
    assert_eq!((stored[1].tokens_in, stored[1].tokens_out), (7, 2));
    assert_eq!(fixture.used().await.today.requests, 1);
    assert!(spare.received_requests().await.unwrap().is_empty());
    let body = &bodies(&primary).await[0];
    assert_eq!(
        body["messages"],
        json!([
            { "role": "system", "content": "Be brief." },
            { "role": "user", "content": "Hi" },
        ])
    );
    assert!(body.get("tools").is_none() && body.get("tool_choice").is_none());
}

#[tokio::test]
async fn each_fallback_trigger_moves_to_the_next_model() {
    let status = |code| ResponseTemplate::new(code).set_body_string(AI_KEY);
    let failures = [
        status(401),
        status(403),
        status(408),
        status(429),
        status(500),
        status(503),
        say(""),
        sse(&[json!({ "error": { "message": "boom" } })]),
        say("late").set_delay(Duration::from_secs(20)),
    ];
    for failure in failures {
        let primary = server(vec![failure]).await;
        let spare = server(vec![say("from spare")]).await;
        let mut fixture = Fixture::with_model(&primary);
        let fallback = fixture.choice(&spare.uri());
        fixture.agent.model.fallbacks.push(fallback);
        let runtime = fixture
            .runtime()
            .with_model_timeout(Duration::from_millis(500));

        let outcome = fixture
            .run_request(runtime, fixture.request("Hi"))
            .await
            .unwrap();

        assert_eq!(outcome.text, "from spare");
        assert!(!format!("{outcome:?}").contains(AI_KEY));
    }
}

#[tokio::test]
async fn an_unreachable_primary_and_a_missing_credential_fall_back_in_order() {
    let spare = server(vec![say("ok")]).await;
    let mut fixture = Fixture::new();
    fixture.agent.model.primary = Some(fixture.choice("http://127.0.0.1:1"));
    let mut unset = fixture.choice(&spare.uri());
    unset.credential_id = None;
    let good = fixture.choice(&spare.uri());
    fixture.agent.model.fallbacks = vec![unset, good];

    assert_eq!(fixture.run("Hi").await.unwrap().text, "ok");
}

#[tokio::test]
async fn a_validation_error_does_not_fall_back_and_is_stored_safely() {
    let primary = server(vec![
        ResponseTemplate::new(400).set_body_string(format!("bad request {AI_KEY}")),
    ])
    .await;
    let spare = server(vec![say("no")]).await;
    let mut fixture = Fixture::with_model(&primary);
    let fallback = fixture.choice(&spare.uri());
    fixture.agent.model.fallbacks.push(fallback);

    let error = fixture.run("Hi").await.unwrap_err();

    assert_eq!(error.kind, TurnErrorKind::Model);
    assert!(spare.received_requests().await.unwrap().is_empty());
    let stored = fixture.stored().await;
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[1].content, error.message);
    assert_eq!(stored[1].error.as_deref(), Some(error.message.as_str()));
    assert!(!format!("{stored:?} {error:?}").contains(AI_KEY));
    assert_eq!(
        *fixture.events.lock().unwrap(),
        [TurnEvent::Error {
            message: error.message
        }]
    );
}

#[tokio::test]
async fn a_failure_after_partial_text_fails_the_turn() {
    let primary = server(vec![sse(&[
        delta(json!({ "content": "Part" })),
        json!({ "error": { "message": "boom" } }),
    ])])
    .await;
    let spare = server(vec![say("no")]).await;
    let mut fixture = Fixture::with_model(&primary);
    let fallback = fixture.choice(&spare.uri());
    fixture.agent.model.fallbacks.push(fallback);

    let error = fixture.run("Hi").await.unwrap_err();

    assert_eq!(error.kind, TurnErrorKind::Interrupted);
    assert_eq!(fixture.streamed(), "Part");
    assert!(spare.received_requests().await.unwrap().is_empty());
    // The partial reply was generated, so it counts.
    assert_eq!(fixture.used().await.today.tokens_out, 1);
}

#[tokio::test]
async fn all_models_failing_and_no_model_are_clear_errors() {
    let primary = server(vec![ResponseTemplate::new(500)]).await;
    let fixture = Fixture::with_model(&primary);
    assert_eq!(
        fixture.run("Hi").await.unwrap_err().kind,
        TurnErrorKind::Model
    );

    let fixture = Fixture::new();
    assert_eq!(
        fixture.run("Hi").await.unwrap_err().kind,
        TurnErrorKind::NoModel
    );
    assert_eq!(fixture.stored().await.len(), 2);
}

#[tokio::test]
async fn cancellation_stops_the_request_and_is_recorded() {
    let primary = server(vec![say("late").set_delay(Duration::from_secs(20))]).await;
    let fixture = Fixture::with_model(&primary);
    let request = fixture.request("Hi");
    let cancel = request.cancel.clone();
    let (result, ()) = tokio::join!(fixture.run_request(fixture.runtime(), request), async {
        while primary.received_requests().await.unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    });

    assert_eq!(result.unwrap_err().kind, TurnErrorKind::Cancelled);
    assert_eq!(fixture.stored().await.len(), 2);
}
