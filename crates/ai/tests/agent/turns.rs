//! Memory, history, knowledge, and budgets.

use std::time::Duration;

use ironpipe_ai::agent::{DEFAULT_BUDGET_MESSAGE, HistoryMessage, HistoryRole, TurnStatus};
use ironpipe_core::{
    AgentChunk, AgentChunkId, AgentKnowledgeFile, Clock as _, KnowledgeFileId, UsageBucket,
    store::{AgentKnowledgeStore as _, AgentUsageStore as _},
};
use serde_json::{Value, json};

use crate::support::*;

/// Role and content of every message sent with request `n`.
async fn sent(server: &wiremock::MockServer, n: usize) -> Vec<(String, String)> {
    bodies(server).await[n]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
            (text(&m["role"]), text(&m["content"]))
        })
        .collect()
}

fn contents(messages: &[(String, String)]) -> Vec<&str> {
    messages
        .iter()
        .map(|(_, content)| content.as_str())
        .collect()
}

#[tokio::test]
async fn memory_loads_the_last_messages_of_the_same_session_only() {
    let primary = server(vec![
        say("r1"),
        say("r2"),
        say("r3"),
        say("other"),
        say("r4"),
    ])
    .await;
    let mut fixture = Fixture::with_model(&primary);
    fixture.agent.memory.limit = 2;
    fixture.run("q1").await.unwrap();
    fixture.run("q2").await.unwrap();
    fixture.run("q3").await.unwrap();
    let mut other = fixture.request("elsewhere");
    other.session_key = "two".into();
    fixture.run_request(fixture.runtime(), other).await.unwrap();
    fixture.agent.memory.enabled = false;
    fixture.run("q4").await.unwrap();

    assert_eq!(contents(&sent(&primary, 2).await), ["q2", "r2", "q3"]);
    assert_eq!(contents(&sent(&primary, 3).await), ["elsewhere"]);
    assert_eq!(contents(&sent(&primary, 4).await), ["q4"]);
}

#[tokio::test]
async fn explicit_history_and_api_instructions_replace_memory() {
    let primary = server(vec![say("r1"), say("r2")]).await;
    let fixture = Fixture::with_model(&primary);
    fixture.run("stored").await.unwrap();
    let mut request = fixture.request("now");
    request.history = Some(vec![
        HistoryMessage {
            role: HistoryRole::User,
            content: "before".into(),
        },
        HistoryMessage {
            role: HistoryRole::Assistant,
            content: "answer".into(),
        },
    ]);
    request.extra_instructions = Some("Use French.".into());
    fixture
        .run_request(fixture.runtime(), request)
        .await
        .unwrap();

    assert_eq!(
        contents(&sent(&primary, 1).await),
        [
            "Additional instructions from the API client:\nUse French.",
            "before",
            "answer",
            "now"
        ]
    );
}

#[tokio::test]
async fn a_window_that_cuts_a_tool_exchange_is_repaired() {
    let primary = server(vec![call(&[("a", "gone", "{}")]), say("r1"), say("r2")]).await;
    let mut fixture = Fixture::with_model(&primary);
    fixture.run("q1").await.unwrap();
    // The window holds the tool result and the answer, but not the call.
    fixture.agent.memory.limit = 2;
    fixture.run("q2").await.unwrap();

    assert_eq!(contents(&sent(&primary, 2).await), ["r1", "q2"]);
}

#[tokio::test]
async fn knowledge_is_added_under_its_heading() {
    let primary = server(vec![say("ok")]).await;
    let fixture = Fixture::with_model(&primary);
    fixture.save().await;
    let file = AgentKnowledgeFile {
        id: KnowledgeFileId::new(),
        agent_id: fixture.agent.id,
        name: "Returns".into(),
        filename: "returns.md".into(),
        format: "md".into(),
        content: String::new(),
        size_bytes: 1,
        created_at: fixture.clock.now(),
    };
    let chunks = (0..6)
        .map(|idx| AgentChunk {
            id: AgentChunkId::new(),
            agent_id: fixture.agent.id,
            file_id: file.id,
            idx,
            text: format!("refunds {idx} {}", "z".repeat(2_000)),
        })
        .collect();
    fixture
        .store
        .add_knowledge_file(file, chunks)
        .await
        .unwrap();

    fixture.run("refunds?").await.unwrap();

    let system = &sent(&primary, 0).await[0].1;
    assert!(system.starts_with("Knowledge\n\nrefunds 0"));
    assert_eq!(system.matches("refunds ").count(), 4);
    assert!(
        system
            .split("\n\n")
            .skip(1)
            .all(|c| c.chars().count() < 1_200)
    );
}

#[tokio::test]
async fn a_reached_budget_stops_before_any_call_for_the_day_and_the_month() {
    let primary = server(vec![say("one"), say("two")]).await;
    let mut fixture = Fixture::with_model(&primary);
    fixture.agent.budget.enabled = true;
    fixture.agent.budget.daily_tokens = Some(15);

    assert_eq!(
        fixture.run("q").await.unwrap().status,
        TurnStatus::Completed
    );
    let stopped = fixture.run("q").await.unwrap();
    assert_eq!(stopped.status, TurnStatus::BudgetStopped);
    assert_eq!(stopped.text, DEFAULT_BUDGET_MESSAGE);
    assert_eq!(primary.received_requests().await.unwrap().len(), 1);
    assert_eq!(fixture.stored().await.len(), 4);

    // A new day resets the daily total but not the monthly one.
    fixture.clock.advance(Duration::from_secs(86_400));
    fixture.agent.budget.monthly_tokens = Some(15);
    fixture.agent.budget.block_message = Some("Come back later.".into());
    assert_eq!(fixture.run("q").await.unwrap().text, "Come back later.");
    fixture.clock.advance(Duration::from_secs(40 * 86_400));
    assert_eq!(fixture.run("q").await.unwrap().text, "two");
}

#[tokio::test]
async fn the_budget_is_checked_again_between_tool_rounds() {
    let primary = server(vec![call(&[("a", "gone", "{}")])]).await;
    let mut fixture = Fixture::with_model(&primary);
    fixture.agent.budget.enabled = true;
    fixture.agent.budget.monthly_tokens = Some(15);

    let outcome = fixture.run("q").await.unwrap();

    assert_eq!(outcome.status, TurnStatus::BudgetStopped);
    assert_eq!(primary.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn usage_is_estimated_when_the_provider_reports_none() {
    let primary = server(vec![sse(&[delta(json!({ "content": "123456789" }))])]).await;
    let fixture = Fixture::with_model(&primary);
    fixture.save().await;
    let day = fixture.clock.now().date_naive();
    let earlier = UsageBucket {
        tokens_in: 1,
        tokens_out: 1,
        requests: 1,
    };
    fixture
        .store
        .add_usage(fixture.agent.id, day, earlier)
        .await
        .unwrap();

    let outcome = fixture.run("12345").await.unwrap();

    assert_eq!((outcome.usage.tokens_in, outcome.usage.tokens_out), (2, 3));
    assert_eq!(fixture.used().await.today.tokens_in, 3);
}
