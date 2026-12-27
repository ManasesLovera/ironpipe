//! Agent shapes: defaults, JSON round trips, unknown fields, and validation.

#![allow(clippy::unwrap_used)] // Test code panics on failure.

use ironpipe_core::{
    Agent, AgentChannelKind, AgentChunk, AgentChunkId, AgentId, AgentKnowledgeFile, AgentMessage,
    AgentMessageId, AgentRole, AgentSession, AgentSessionId, AgentToolCall, AgentUsage,
    CredentialId, KnowledgeFileId, MessageView, SessionView, WorkflowId, parse_agent_update,
    validate_agent,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

fn credential() -> String {
    CredentialId::new().to_string()
}

/// A valid update with every part filled in.
fn update() -> Value {
    let guard = json!({
        "blocked_keywords": { "enabled": true, "words": ["x"], "action": "redact" },
        "jailbreak": { "enabled": true },
        "nsfw": { "enabled": true, "words": ["y"] },
        "pii": { "enabled": true, "action": "block" },
        "secrets": { "enabled": true, "action": "redact" },
        "topical_alignment": { "enabled": true, "topics": ["orders"] },
        "url_control": { "enabled": true, "mode": "allow", "domains": ["example.com"] },
        "max_chars": 100
    });
    let channel =
        |kind: &str, config: Value| json!({ "kind": kind, "enabled": true, "config": config });
    json!({
        "revision": 1,
        "name": "Helper",
        "slug": "helper-1",
        "description": "d",
        "instructions": "i",
        "model": {
            "primary": { "credential_id": credential(), "model": "m" },
            "fallbacks": [{ "credential_id": null, "model": "n" }],
            "temperature": 0.5,
            "max_output_tokens": 100
        },
        "memory": { "enabled": false, "limit": 0 },
        "web_search": { "enabled": true, "credential_id": credential(), "max_results": 10 },
        "guardrails": { "block_message": "No.", "input": guard, "output": guard },
        "budget": { "enabled": true, "daily_tokens": 1, "monthly_tokens": null, "block_message": "b" },
        "schedule": { "enabled": true, "cron": "0 9 * * *", "prompt": "p" },
        "channels": [
            channel("web", json!({
                "title": "t", "welcome_message": "w", "access": "password",
                "password_credential": credential(),
                "allowed_origins": "https://a.example, http://localhost:3000"
            })),
            channel("api", json!({})),
            channel("whatsapp_cloud", json!({ "credential_id": credential() })),
            channel("instagram", json!({ "credential_id": credential() })),
            channel("whatsapp_web", json!({}))
        ],
        "tools": [{
            "kind": "workflow", "name": "lookup_order", "description": "d",
            "workflow_id": WorkflowId::new().to_string(), "trigger_node": null, "enabled": true
        }]
    })
}

fn paths(value: Value) -> Vec<String> {
    let issues = match parse_agent_update(value) {
        Ok(update) => validate_agent(&update),
        Err(issues) => issues,
    };
    issues.into_iter().map(|issue| issue.path).collect()
}

/// The issue paths after setting the value at a JSON pointer.
fn with(pointer: &str, value: Value) -> Vec<String> {
    let mut body = update();
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    match body.pointer_mut(parent).unwrap() {
        Value::Array(items) => items[key.parse::<usize>().unwrap()] = value,
        object => object[key] = value,
    }
    paths(body)
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) {
    let mut json = serde_json::to_value(value).unwrap();
    assert_eq!(&serde_json::from_value::<T>(json.clone()).unwrap(), value);
    json["surprise"] = json!(1);
    assert!(serde_json::from_value::<T>(json).is_err());
}

#[test]
fn documented_defaults_apply() {
    let now = "2026-01-01T00:00:00Z".parse().unwrap();
    let agent = serde_json::to_value(Agent::new(AgentId::new(), "A", "a", now)).unwrap();
    let rules = json!({
        "blocked_keywords": { "enabled": false, "words": [], "action": "block" },
        "jailbreak": { "enabled": false },
        "nsfw": { "enabled": false, "words": [] },
        "pii": { "enabled": false, "action": "redact" },
        "secrets": { "enabled": false, "action": "redact" },
        "topical_alignment": { "enabled": false, "topics": [] },
        "url_control": { "enabled": false, "mode": "deny", "domains": [] },
        "max_chars": 0
    });
    assert_eq!(
        agent["guardrails"],
        json!({
            "block_message": "Sorry, I cannot help with that request.",
            "input": rules,
            "output": rules
        })
    );
    assert_eq!(
        agent["model"],
        json!({ "primary": null, "fallbacks": [], "temperature": 0.7, "max_output_tokens": null })
    );
    assert_eq!(agent["memory"], json!({ "enabled": true, "limit": 20 }));
    assert_eq!(
        agent["web_search"],
        json!({ "enabled": false, "credential_id": null, "max_results": 5 })
    );
    assert_eq!(
        agent["budget"],
        json!({ "enabled": false, "daily_tokens": null, "monthly_tokens": null, "block_message": null })
    );
    assert_eq!(agent["revision"], 1);

    let parsed = parse_agent_update(update()).unwrap();
    assert_eq!(
        Value::Object(parsed.tools[0].parameters.clone()),
        json!({ "type": "object", "properties": {}, "additionalProperties": true })
    );
    assert_eq!(parsed.channels[2].kind, AgentChannelKind::WhatsappCloud);
}

#[test]
fn every_shape_round_trips_and_rejects_unknown_fields() {
    let now = "2026-01-01T00:00:00.123Z".parse().unwrap();
    let parsed = parse_agent_update(update()).unwrap();
    let mut agent = Agent::new(AgentId::new(), "A", "a", now);
    agent.model = parsed.model.clone();
    agent.guardrails = parsed.guardrails.clone();
    agent.channels = parsed.channels.clone();
    agent.tools = parsed.tools.clone();
    round_trip(&agent);
    round_trip(&parsed);
    round_trip(&agent.model);
    round_trip(&agent.model.fallbacks[0]);
    round_trip(&agent.memory);
    round_trip(&agent.web_search);
    round_trip(&agent.guardrails);
    let rules = &agent.guardrails.input;
    round_trip(rules);
    round_trip(&rules.blocked_keywords);
    round_trip(&rules.jailbreak);
    round_trip(&rules.nsfw);
    round_trip(&rules.pii);
    round_trip(&rules.topical_alignment);
    round_trip(&rules.url_control);
    round_trip(&agent.budget);
    round_trip(&agent.schedule);
    round_trip(&agent.channels[0]);
    round_trip(&agent.tools[0]);

    let file = AgentKnowledgeFile {
        id: KnowledgeFileId::new(),
        agent_id: agent.id,
        name: "n".into(),
        filename: "n.md".into(),
        format: "md".into(),
        content: "c".into(),
        size_bytes: 1,
        created_at: now,
    };
    round_trip(&file);
    round_trip(&file.meta());
    round_trip(&AgentChunk {
        id: AgentChunkId::new(),
        agent_id: agent.id,
        file_id: file.id,
        idx: 0,
        text: "t".into(),
    });
    let session = AgentSession {
        id: AgentSessionId::new(),
        agent_id: agent.id,
        channel: "test".into(),
        session_key: "test:1".into(),
        title: "t".into(),
        external_user: None,
        created_at: now,
        updated_at: now,
    };
    round_trip(&session);
    round_trip(&SessionView {
        id: session.id,
        channel: session.channel.clone(),
        session_key: session.session_key.clone(),
        title: session.title.clone(),
        external_user: None,
        message_count: 1,
        tokens_in: 2,
        tokens_out: 3,
        created_at: now,
        updated_at: now,
    });
    let message = AgentMessage {
        id: AgentMessageId::new(),
        agent_id: agent.id,
        session_id: session.id,
        role: AgentRole::Tool,
        content: "c".into(),
        tool_calls: vec![AgentToolCall {
            id: "1".into(),
            name: "n".into(),
            arguments: "{}".into(),
        }],
        tool_call_id: Some("1".into()),
        name: Some("n".into()),
        model: None,
        tokens_in: 0,
        tokens_out: 0,
        error: None,
        created_at: now,
    };
    round_trip(&message);
    round_trip(&message.tool_calls[0]);
    round_trip(&MessageView::from(message));
    round_trip(&AgentUsage::default());
    round_trip(&AgentUsage::default().today);
}

#[test]
fn parse_errors_carry_the_path() {
    assert_eq!(paths(update()), Vec::<String>::new());
    for (pointer, value, path) in [
        (
            "/guardrails/input/pii/action",
            json!("drop"),
            "guardrails.input.pii.action",
        ),
        (
            "/guardrails/output/spam",
            json!({}),
            "guardrails.output.spam",
        ),
        (
            "/model/primary/credential_id",
            json!("nope"),
            "model.primary.credential_id",
        ),
        ("/budget/daily_tokens", json!(-1), "budget.daily_tokens"),
        ("/channels/1/kind", json!("sms"), "channels[1].kind"),
        ("/surprise", json!(1), "surprise"),
    ] {
        assert_eq!(with(pointer, value), [path], "{pointer}");
    }
    // A partial body must not erase settings.
    let mut body = update();
    body.as_object_mut().unwrap().remove("tools");
    assert!(parse_agent_update(body).is_err());
}

#[test]
fn every_rule_reports_its_path() {
    let long = |n: usize| json!("é".repeat(n));
    let many = |n: usize| json!(vec!["a"; n]);
    let choice = json!({ "model": "m" });
    let cases: Vec<(&str, Value, &str)> = vec![
        ("/name", json!("  "), "name"),
        ("/name", long(121), "name"),
        ("/slug", json!(""), "slug"),
        ("/slug", json!("-a"), "slug"),
        ("/slug", json!("A"), "slug"),
        ("/slug", long(65), "slug"),
        ("/description", long(2_001), "description"),
        ("/instructions", long(50_001), "instructions"),
        ("/model/primary/model", json!(""), "model.primary.model"),
        (
            "/model/fallbacks",
            json!(vec![choice; 6]),
            "model.fallbacks",
        ),
        (
            "/model/fallbacks/0/model",
            long(201),
            "model.fallbacks[0].model",
        ),
        ("/model/temperature", json!(2.1), "model.temperature"),
        ("/model/temperature", json!(-0.1), "model.temperature"),
        (
            "/model/max_output_tokens",
            json!(0),
            "model.max_output_tokens",
        ),
        (
            "/model/max_output_tokens",
            json!(200_001),
            "model.max_output_tokens",
        ),
        ("/memory/limit", json!(201), "memory.limit"),
        (
            "/web_search/credential_id",
            json!(""),
            "web_search.credential_id",
        ),
        (
            "/web_search/max_results",
            json!(0),
            "web_search.max_results",
        ),
        (
            "/web_search/max_results",
            json!(11),
            "web_search.max_results",
        ),
        (
            "/guardrails/block_message",
            long(501),
            "guardrails.block_message",
        ),
        (
            "/guardrails/input/blocked_keywords/words",
            many(101),
            "guardrails.input.blocked_keywords.words",
        ),
        (
            "/guardrails/input/blocked_keywords/words",
            json!([""]),
            "guardrails.input.blocked_keywords.words[0]",
        ),
        (
            "/guardrails/output/nsfw/words",
            json!([long(201)]),
            "guardrails.output.nsfw.words[0]",
        ),
        (
            "/guardrails/input/topical_alignment/topics",
            many(21),
            "guardrails.input.topical_alignment.topics",
        ),
        (
            "/guardrails/input/url_control/domains",
            many(101),
            "guardrails.input.url_control.domains",
        ),
        (
            "/guardrails/input/url_control/domains",
            json!(["https://a.com"]),
            "guardrails.input.url_control.domains[0]",
        ),
        (
            "/guardrails/input/url_control/domains",
            json!(["A.com"]),
            "guardrails.input.url_control.domains[0]",
        ),
        (
            "/guardrails/input/max_chars",
            json!(50_001),
            "guardrails.input.max_chars",
        ),
        ("/budget/daily_tokens", json!(0), "budget.daily_tokens"),
        (
            "/budget/monthly_tokens",
            json!(u64::MAX),
            "budget.monthly_tokens",
        ),
        ("/budget/block_message", long(501), "budget.block_message"),
        ("/schedule/prompt", json!(""), "schedule.prompt"),
        ("/schedule/prompt", long(4_001), "schedule.prompt"),
        (
            "/channels/1/kind",
            json!("whatsapp_web"),
            "channels[4].kind",
        ),
        (
            "/channels/1/config",
            json!({ "x": 1 }),
            "channels[1].config.x",
        ),
        (
            "/channels/0/config/password_credential",
            json!(null),
            "channels[0].config.password_credential",
        ),
        (
            "/channels/0/config/access",
            json!("open"),
            "channels[0].config.access",
        ),
        (
            "/channels/0/config/allowed_origins",
            json!("https://a.example/path"),
            "channels[0].config.allowed_origins",
        ),
        (
            "/channels/2/config",
            json!({}),
            "channels[2].config.credential_id",
        ),
        (
            "/channels/3/config/credential_id",
            json!("x"),
            "channels[3].config.credential_id",
        ),
        ("/tools/0/name", json!("1st"), "tools[0].name"),
        ("/tools/0/name", long(65), "tools[0].name"),
        ("/tools/0/trigger_node", json!(""), "tools[0].trigger_node"),
        (
            "/tools/0/parameters",
            json!({ "type": "array" }),
            "tools[0].parameters",
        ),
    ];
    for (pointer, value, path) in cases {
        assert_eq!(with(pointer, value.clone()), [path], "{pointer} = {value}");
    }
}

#[test]
fn duplicates_are_reported_together_with_other_problems() {
    let mut body = update();
    let mut copy = body["tools"][0].clone();
    copy["name"] = json!("LOOKUP_ORDER");
    body["tools"].as_array_mut().unwrap().push(copy);
    let channel = body["channels"][1].clone();
    body["channels"].as_array_mut().unwrap().push(channel);
    body["name"] = json!("");
    assert_eq!(
        paths(body),
        ["name", "channels[5].kind", "tools[1].name", "tools[1].name"]
    );
}

#[test]
fn limits_themselves_are_accepted() {
    for (pointer, value) in [
        ("/name", json!("é".repeat(120))),
        ("/slug", json!("a".repeat(64))),
        ("/model/temperature", json!(2)),
        ("/model/max_output_tokens", json!(200_000)),
        ("/model/primary", json!(null)),
        ("/memory/limit", json!(200)),
        ("/guardrails/input/max_chars", json!(50_000)),
        (
            "/guardrails/input/url_control/domains",
            json!(["localhost", "bücher.example"]),
        ),
    ] {
        assert_eq!(with(pointer, value), Vec::<String>::new(), "{pointer}");
    }
}
