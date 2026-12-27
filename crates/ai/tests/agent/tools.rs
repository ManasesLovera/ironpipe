use std::time::Duration;

use ironpipe_ai::agent::{TurnErrorKind, TurnEvent, select_trigger};
use ironpipe_core::{
    AgentTool, AgentToolId, AgentToolKind, Workflow, WorkflowId, store::SettingsStore as _,
};
use serde_json::{Value, json};
use wiremock::ResponseTemplate;

use crate::support::*;

fn tool(name: &str) -> AgentTool {
    AgentTool {
        id: AgentToolId::new(),
        kind: AgentToolKind::Workflow,
        name: name.into(),
        description: "Finds an order.".into(),
        workflow_id: WorkflowId::new(),
        trigger_node: Some("start".into()),
        parameters: serde_json::from_value(json!({ "type": "object" })).unwrap(),
        enabled: true,
    }
}

/// The content of the tool messages sent with the second model request.
async fn results(server: &wiremock::MockServer) -> Vec<String> {
    bodies(server).await[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["content"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_workflow_tool_gets_fragmented_arguments_and_returns_its_items() {
    let fragment = |value: Value| delta(json!({ "tool_calls": [value] }));
    let primary = server(vec![
        sse(&[
            fragment(json!({ "index": 0, "id": "c1", "function": { "name": "lookup", "arguments": "" } })),
            fragment(json!({ "index": 0, "function": { "arguments": "{\"order\":" } })),
            fragment(json!({ "index": 0, "function": { "arguments": "\"A1\"}" } })),
            usage(20, 4),
        ]),
        say("Shipped."),
    ])
    .await;
    let mut fixture = Fixture::with_model(&primary);
    let mut hidden = tool("hidden");
    hidden.enabled = false;
    fixture.agent.tools = vec![tool("lookup"), hidden];
    fixture
        .runner
        .script
        .lock()
        .unwrap()
        .push_back(Run::Items(vec![json!({ "state": "shipped" })]));

    let outcome = fixture.run("Where is A1?").await.unwrap();

    assert_eq!(outcome.text, "Shipped.");
    assert_eq!((outcome.usage.tokens_in, outcome.usage.requests), (30, 2));
    {
        let requests = fixture.runner.requests.lock().unwrap();
        assert_eq!(requests[0].workflow_id, fixture.agent.tools[0].workflow_id);
        assert_eq!(requests[0].trigger_node.as_deref(), Some("start"));
        assert_eq!(
            Value::Object(requests[0].arguments.clone()),
            json!({ "order": "A1" })
        );
    }
    assert_eq!(
        results(&primary).await,
        [r#"[{"json":{"state":"shipped"}}]"#]
    );
    let sent = bodies(&primary).await;
    assert_eq!(sent[0]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(sent[0]["tool_choice"], "auto");
    assert_eq!(sent[1]["messages"][1]["content"], Value::Null);
    assert_eq!(sent[1]["messages"][1]["tool_calls"][0]["id"], "c1");
    assert_eq!(sent[1]["messages"][2]["tool_call_id"], "c1");
    let stored = fixture.stored().await;
    assert_eq!(stored.len(), 4);
    assert_eq!(stored[1].tool_calls[0].name, "lookup");
    assert_eq!((stored[1].tokens_in, stored[3].tokens_in), (20, 10));
    assert_eq!(stored[2].tool_call_id.as_deref(), Some("c1"));
    assert_eq!(stored[2].name.as_deref(), Some("lookup"));
    assert!(
        fixture
            .events
            .lock()
            .unwrap()
            .contains(&TurnEvent::ToolEnd {
                name: "lookup".into(),
                ok: true
            })
    );
}

#[tokio::test]
async fn tool_failures_and_bad_arguments_go_to_the_model() {
    let primary = server(vec![
        call(&[
            ("a", "lookup", "{}"),
            ("b", "lookup", "not json"),
            ("c", "lookup", "[1]"),
            ("d", "nothing", "{}"),
            ("e", "lookup", ""),
        ]),
        say("Sorry."),
    ])
    .await;
    let mut fixture = Fixture::with_model(&primary);
    fixture.agent.tools = vec![tool("lookup")];
    fixture.runner.script.lock().unwrap().extend([
        Run::Fail("The workflow has no published version."),
        Run::Items(vec![json!({ "big": "é".repeat(40_000) })]),
    ]);

    assert_eq!(fixture.run("Go").await.unwrap().text, "Sorry.");

    let results = results(&primary).await;
    assert_eq!(results[0], "Error: The workflow has no published version.");
    assert!(results[1].contains("not a JSON object"));
    assert!(results[2].contains("not a JSON object"));
    assert!(results[3].contains("no tool"));
    assert!(results[4].len() <= 32 * 1024);
    assert!(results[4].ends_with("[truncated]"));
}

#[tokio::test]
async fn a_slow_tool_times_out_on_the_clock_and_is_cancelled() {
    let primary = server(vec![call(&[("a", "lookup", "{}")]), say("Too slow.")]).await;
    let mut fixture = Fixture::with_model(&primary);
    fixture.agent.tools = vec![tool("lookup")];
    fixture.runner.script.lock().unwrap().push_back(Run::Hang);

    let (outcome, ()) = tokio::join!(fixture.run("Go"), async {
        fixture.runner.started.notified().await;
        fixture.clock.advance(Duration::from_secs(121));
    });

    assert_eq!(outcome.unwrap().text, "Too slow.");
    assert!(results(&primary).await[0].contains("took too long"));
    assert!(
        fixture.runner.requests.lock().unwrap()[0]
            .cancel
            .is_cancelled()
    );
}

#[tokio::test]
async fn cancelling_during_a_tool_ends_the_turn() {
    let primary = server(vec![call(&[("a", "lookup", "{}")])]).await;
    let mut fixture = Fixture::with_model(&primary);
    fixture.agent.tools = vec![tool("lookup")];
    fixture.runner.script.lock().unwrap().push_back(Run::Hang);
    let request = fixture.request("Go");
    let cancel = request.cancel.clone();

    let (result, ()) = tokio::join!(fixture.run_request(fixture.runtime(), request), async {
        fixture.runner.started.notified().await;
        cancel.cancel();
    });

    assert_eq!(result.unwrap_err().kind, TurnErrorKind::Cancelled);
    assert!(
        fixture.runner.requests.lock().unwrap()[0]
            .cancel
            .is_cancelled()
    );
}

#[tokio::test]
async fn the_loop_stops_after_eight_model_calls() {
    let primary = server((0..9).map(|_| call(&[("a", "lookup", "{}")])).collect()).await;
    let mut fixture = Fixture::with_model(&primary);
    fixture.agent.tools = vec![tool("lookup")];
    fixture
        .runner
        .script
        .lock()
        .unwrap()
        .extend((0..7).map(|_| Run::Items(vec![])));

    let error = fixture.run("Go").await.unwrap_err();

    assert_eq!(error.kind, TurnErrorKind::TooManyToolRounds);
    assert_eq!(primary.received_requests().await.unwrap().len(), 8);
    assert_eq!(fixture.runner.requests.lock().unwrap().len(), 7);
}

/// A fixture with web search on, using `exa` as the search service.
async fn searching(primary: &wiremock::MockServer, exa: &wiremock::MockServer) -> Fixture {
    let mut fixture = Fixture::with_model(primary);
    fixture.agent.web_search.enabled = true;
    fixture.agent.web_search.max_results = 2;
    fixture.agent.web_search.credential_id =
        Some(fixture.credentials.add("exa", &[("api_key", EXA_KEY)]));
    fixture
        .store
        .set_settings([("exa.api_base".to_owned(), json!(exa.uri()))].into())
        .await
        .unwrap();
    fixture
}

#[tokio::test]
async fn web_search_sends_the_key_and_truncates_results() {
    let primary = server(vec![
        call(&[("a", "web_search", r#"{"query":"rust"}"#)]),
        say("Done."),
    ])
    .await;
    let hit = json!({ "title": "T", "url": "https://example.com", "text": format!("{EXA_KEY}{}", "x".repeat(9_000)) });
    let exa = server(vec![
        ResponseTemplate::new(200).set_body_json(json!({ "results": [hit, hit, hit] })),
    ])
    .await;
    let fixture = searching(&primary, &exa).await;

    fixture.run("Search").await.unwrap();

    let request = &exa.received_requests().await.unwrap()[0];
    assert_eq!(request.url.path(), "/search");
    assert_eq!(request.headers["x-api-key"], EXA_KEY);
    assert_eq!(
        bodies(&exa).await[0],
        json!({ "query": "rust", "numResults": 2, "contents": { "text": { "maxCharacters": 4000 } } })
    );
    let found: Vec<Value> = serde_json::from_str(&results(&primary).await[0]).unwrap();
    assert_eq!(found.len(), 2);
    let length: usize = ["title", "url", "text"]
        .iter()
        .map(|key| found[0][key].as_str().unwrap().chars().count())
        .sum();
    assert!(length <= 4_000);
    assert!(!format!("{:?}", fixture.stored().await).contains(EXA_KEY));
}

#[tokio::test]
async fn a_search_error_is_a_tool_error_without_retry_or_key() {
    let primary = server(vec![
        call(&[("a", "web_search", r#"{"query":"rust"}"#)]),
        say("Done."),
    ])
    .await;
    let exa = server(vec![ResponseTemplate::new(500).set_body_string(EXA_KEY)]).await;
    let fixture = searching(&primary, &exa).await;

    fixture.run("Search").await.unwrap();

    assert_eq!(
        results(&primary).await,
        ["Error: The search service returned HTTP 500."]
    );
    assert_eq!(exa.received_requests().await.unwrap().len(), 1);
}

#[test]
fn the_trigger_is_chosen_in_the_contract_order() {
    let workflow = |kinds: &[(&str, &str)]| -> Workflow {
        let nodes: Vec<Value> = kinds
            .iter()
            .map(|(id, kind)| json!({ "id": id, "type": kind, "type_version": 1, "name": id }))
            .collect();
        serde_json::from_value(json!({ "format": 1, "name": "w", "nodes": nodes })).unwrap()
    };
    let all = workflow(&[
        ("set", "data.set"),
        ("hook", "trigger.webhook"),
        ("call", "trigger.workflow_call"),
        ("manual", "trigger.manual"),
    ]);
    assert_eq!(select_trigger(&all, None), Some("manual"));
    assert_eq!(select_trigger(&all, Some("hook")), Some("hook"));
    assert_eq!(select_trigger(&all, Some("set")), None);
    let called = workflow(&[
        ("hook", "trigger.webhook"),
        ("call", "trigger.workflow_call"),
    ]);
    assert_eq!(select_trigger(&called, None), Some("call"));
    assert_eq!(
        select_trigger(&workflow(&[("hook", "trigger.webhook")]), None),
        Some("hook")
    );
    assert_eq!(
        select_trigger(&workflow(&[("set", "data.set")]), None),
        None
    );
}
