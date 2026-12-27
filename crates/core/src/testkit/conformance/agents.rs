//! Checks of the agent stores.

use std::sync::Arc;

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::json;

use super::{at, race};
use crate::{
    Agent, AgentChannel, AgentChannelId, AgentChannelKind, AgentChunk, AgentChunkId, AgentId,
    AgentKnowledgeFile, AgentMessage, AgentMessageId, AgentRole, AgentSession, AgentSessionId,
    AgentTool, AgentToolCall, AgentToolId, AgentToolKind, CredentialId, KnowledgeFileId,
    ModelChoice, UsageBucket, WorkflowId, store::*,
};

fn channel(kind: AgentChannelKind) -> AgentChannel {
    AgentChannel {
        id: AgentChannelId::new(),
        kind,
        enabled: true,
        config: [("title".to_owned(), json!("Hello"))].into_iter().collect(),
    }
}

fn tool(name: &str) -> AgentTool {
    AgentTool {
        id: AgentToolId::new(),
        kind: AgentToolKind::Workflow,
        name: name.into(),
        description: "Does a thing".into(),
        workflow_id: WorkflowId::new(),
        trigger_node: Some("start".into()),
        parameters: [("type".to_owned(), json!("object"))].into_iter().collect(),
        enabled: false,
    }
}

/// An agent with no default settings left out of storage.
fn full_agent(slug: &str) -> Agent {
    let mut agent = Agent::new(AgentId::new(), slug, slug, at(1));
    agent.description = "d".into();
    agent.instructions = "Be kind.".into();
    agent.model.primary = Some(ModelChoice {
        credential_id: Some(CredentialId::new()),
        model: "m".into(),
    });
    agent.model.temperature = 1.5;
    agent.memory.limit = 3;
    agent.web_search.max_results = 2;
    agent.guardrails.input.pii.enabled = true;
    agent.budget.daily_tokens = Some(10);
    agent.schedule.prompt = "Go".into();
    agent.channels = vec![
        channel(AgentChannelKind::Web),
        channel(AgentChannelKind::Api),
    ];
    agent.tools = vec![tool("zeta"), tool("alpha")];
    agent
}

async fn agent(store: &impl Store, slug: &str) -> Agent {
    store
        .create_agent(Agent::new(AgentId::new(), slug, slug, at(1)))
        .await
        .unwrap()
}

fn assert_exists<T: std::fmt::Debug>(result: Result<T, StoreError>) {
    assert!(
        matches!(result, Err(StoreError::AlreadyExists(_))),
        "{result:?}"
    );
}

fn assert_missing<T: std::fmt::Debug>(result: Result<T, StoreError>) {
    assert!(
        matches!(result, Err(StoreError::NotFound { .. })),
        "{result:?}"
    );
}

async fn records(store: &impl Store) {
    let first = store.create_agent(full_agent("first")).await.unwrap();
    assert_eq!(first.revision, 1);
    assert_eq!(
        store.get_agent(first.id).await.unwrap(),
        Some(first.clone())
    );
    assert_eq!(
        store.find_agent_by_slug("first").await.unwrap(),
        Some(first.clone())
    );
    assert_eq!(store.find_agent_by_slug("none").await.unwrap(), None);
    assert_eq!(store.get_agent(AgentId::new()).await.unwrap(), None);

    assert_exists(store.create_agent(full_agent("first")).await);
    let mut taken = full_agent("other");
    taken.channels = vec![first.channels[0].clone()];
    assert_exists(store.create_agent(taken).await);
    let mut taken = full_agent("other");
    taken.tools = vec![first.tools[0].clone()];
    assert_exists(store.create_agent(taken).await);
    let mut twice = full_agent("other");
    twice.tools = vec![tool("same"), tool("SAME")];
    assert_exists(store.create_agent(twice).await);
    // Failed creations leave nothing behind.
    assert_eq!(store.find_agent_by_slug("other").await.unwrap(), None);

    let second = agent(store, "second").await;
    assert_eq!(
        store.list_agents().await.unwrap(),
        vec![first.clone(), second.clone()]
    );

    // Kinds swap between kept channels, one tool goes, and the order is the caller's.
    let mut update = first.to_update();
    update.name = "Renamed".into();
    update.channels[0].kind = AgentChannelKind::Api;
    update.channels[1].kind = AgentChannelKind::Web;
    update.tools.remove(0);
    update.tools.push(tool("beta"));
    let saved = store
        .update_agent(first.id, update.clone(), at(2))
        .await
        .unwrap();
    assert_eq!(saved.revision, 2);
    assert_eq!(saved.updated_at, at(2));
    assert_eq!(saved.created_at, at(1));
    assert_eq!(saved.channels, update.channels);
    assert_eq!(saved.tools, update.tools);
    assert_eq!(
        store.get_agent(first.id).await.unwrap(),
        Some(saved.clone())
    );

    assert_eq!(
        store.update_agent(first.id, update, at(3)).await,
        Err(StoreError::RevisionConflict { current: 2 })
    );
    let mut clash = saved.to_update();
    clash.slug = "second".into();
    assert_exists(store.update_agent(first.id, clash, at(3)).await);
    let mut clash = second.to_update();
    clash.channels = vec![saved.channels[0].clone()];
    assert_exists(store.update_agent(second.id, clash, at(3)).await);
    assert_eq!(store.get_agent(first.id).await.unwrap(), Some(saved));
    assert_eq!(store.get_agent(second.id).await.unwrap(), Some(second));
    assert_missing(
        store
            .update_agent(AgentId::new(), first.to_update(), at(3))
            .await,
    );
    assert_missing(store.delete_agent(AgentId::new()).await);
}

async fn parts(store: &impl Store) {
    let id = agent(store, "parts").await.id;
    let mut web = channel(AgentChannelKind::Web);
    store
        .put_agent_channel(id, web.clone(), at(2))
        .await
        .unwrap();
    web.enabled = false;
    store
        .put_agent_channel(id, web.clone(), at(3))
        .await
        .unwrap();
    assert_eq!(
        store.get_agent_channel(web.id).await.unwrap(),
        Some((id, web.clone()))
    );
    assert_exists(
        store
            .put_agent_channel(id, channel(AgentChannelKind::Web), at(3))
            .await,
    );
    let mut lookup = tool("lookup");
    store
        .put_agent_tool(id, lookup.clone(), at(4))
        .await
        .unwrap();
    lookup.description = "New".into();
    store
        .put_agent_tool(id, lookup.clone(), at(5))
        .await
        .unwrap();
    assert_exists(store.put_agent_tool(id, tool("LOOKUP"), at(5)).await);
    let saved = store.get_agent(id).await.unwrap().unwrap();
    assert_eq!((saved.revision, saved.updated_at), (5, at(5)));
    assert_eq!(saved.channels, vec![web.clone()]);
    assert_eq!(saved.tools, vec![lookup.clone()]);

    store.delete_agent_channel(id, web.id, at(6)).await.unwrap();
    store.delete_agent_tool(id, lookup.id, at(6)).await.unwrap();
    assert_eq!(store.get_agent_channel(web.id).await.unwrap(), None);
    assert_missing(store.delete_agent_channel(id, web.id, at(7)).await);
    assert_missing(store.delete_agent_tool(id, lookup.id, at(7)).await);
    assert_missing(store.put_agent_tool(AgentId::new(), lookup, at(7)).await);
    assert_eq!(store.get_agent(id).await.unwrap().unwrap().revision, 7);
}

async fn events_and_schedule(store: &impl Store) {
    let record = store.create_agent(full_agent("events")).await.unwrap();
    let (web, api) = (record.channels[0].id, record.channels[1].id);
    let seen = async |channel, event: &str, second| {
        store
            .record_channel_event(channel, event, at(second))
            .await
            .unwrap()
    };
    assert!(seen(web, "a", 1).await);
    assert!(!seen(web, "a", 9).await);
    assert!(seen(api, "a", 2).await);
    assert!(seen(web, "b", 3).await);
    assert_eq!(store.prune_channel_events(at(3)).await.unwrap(), 2);
    assert!(!seen(web, "b", 4).await);
    assert!(seen(web, "a", 4).await);
    assert_missing(
        store
            .record_channel_event(AgentChannelId::new(), "a", at(4))
            .await,
    );

    // Editing a kept channel keeps its events.
    store
        .update_agent(record.id, record.to_update(), at(5))
        .await
        .unwrap();
    assert!(!seen(web, "a", 5).await);

    assert_eq!(store.schedule_last_fired(record.id).await.unwrap(), None);
    for second in [10, 20] {
        store
            .set_schedule_last_fired(record.id, at(second))
            .await
            .unwrap();
        assert_eq!(
            store.schedule_last_fired(record.id).await.unwrap(),
            Some(at(second))
        );
    }
    assert_missing(store.set_schedule_last_fired(AgentId::new(), at(1)).await);
}

fn file(agent_id: AgentId, name: &str, created: i64) -> AgentKnowledgeFile {
    AgentKnowledgeFile {
        id: KnowledgeFileId::new(),
        agent_id,
        name: name.into(),
        filename: format!("{name}.md"),
        format: "md".into(),
        content: format!("# {name}"),
        size_bytes: 42,
        created_at: at(created),
    }
}

fn chunk(file: &AgentKnowledgeFile, idx: u32, text: &str) -> AgentChunk {
    AgentChunk {
        id: AgentChunkId::new(),
        agent_id: file.agent_id,
        file_id: file.id,
        idx,
        text: text.into(),
    }
}

async fn texts(store: &impl Store, agent_id: AgentId, query: &str, limit: u32) -> Vec<String> {
    store
        .search_chunks(agent_id, query, limit)
        .await
        .unwrap()
        .into_iter()
        .map(|hit| hit.chunk.text)
        .collect()
}

async fn knowledge(store: &impl Store) {
    let id = agent(store, "knows").await.id;
    let other = agent(store, "other").await.id;
    let fruit = file(id, "fruit", 2);
    let tools = file(id, "tools", 1);
    let foreign = file(other, "foreign", 1);
    let best = chunk(&fruit, 1, "apple banana cherry");
    store
        .add_knowledge_file(
            fruit.clone(),
            vec![
                chunk(&fruit, 0, "apple grows on a tree in the old garden"),
                best.clone(),
            ],
        )
        .await
        .unwrap();
    store
        .add_knowledge_file(
            tools.clone(),
            vec![chunk(&tools, 0, "hammer and nails or saw")],
        )
        .await
        .unwrap();
    store
        .add_knowledge_file(foreign.clone(), vec![chunk(&foreign, 0, "apple")])
        .await
        .unwrap();

    let hits = store
        .search_chunks(id, "Apple, BANANA? cherry!", 10)
        .await
        .unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!((&hits[0].chunk, &hits[0].file), (&best, &fruit.meta()));
    assert_eq!(texts(store, id, "apple banana", 1).await, [best.text]);
    assert!(texts(store, id, "apple", 0).await.is_empty());
    // Operators and quotes are plain words, and no word means no result.
    assert_eq!(
        texts(store, id, "\"saw\" OR NEAR(* -", 10).await,
        ["hammer and nails or saw"]
    );
    assert!(texts(store, id, " \"*():^- ", 10).await.is_empty());
    assert!(texts(store, id, "", 10).await.is_empty());
    let long: String = (0..5_000).map(|i| format!("w{i} ")).collect();
    assert_eq!(
        texts(store, id, &format!("{long}hammer"), 10).await.len(),
        1
    );

    assert_eq!(
        store.list_knowledge_files(id).await.unwrap(),
        [tools.meta(), fruit.meta()]
    );
    assert_eq!(
        store.get_knowledge_file(id, fruit.id).await.unwrap(),
        Some(fruit.clone())
    );
    assert_eq!(
        store.get_knowledge_file(other, fruit.id).await.unwrap(),
        None
    );
    assert_missing(store.delete_knowledge_file(other, fruit.id).await);

    // A failed addition stores neither the file nor a chunk.
    let bad = file(id, "bad", 3);
    let duplicate = chunk(&bad, 0, "zebra");
    assert_exists(
        store
            .add_knowledge_file(bad.clone(), vec![duplicate.clone(), duplicate])
            .await,
    );
    assert!(matches!(
        store
            .add_knowledge_file(bad.clone(), vec![chunk(&fruit, 9, "zebra")])
            .await,
        Err(StoreError::Conflict(_))
    ));
    assert_eq!(store.get_knowledge_file(id, bad.id).await.unwrap(), None);
    assert!(texts(store, id, "zebra", 10).await.is_empty());
    assert_missing(
        store
            .add_knowledge_file(file(AgentId::new(), "x", 1), Vec::new())
            .await,
    );

    store.delete_knowledge_file(id, fruit.id).await.unwrap();
    assert!(texts(store, id, "apple", 10).await.is_empty());
    assert_eq!(texts(store, other, "apple", 10).await, ["apple"]);
    assert_missing(store.delete_knowledge_file(id, fruit.id).await);
}

fn session(agent_id: AgentId, channel: &str, key: &str, second: i64) -> AgentSession {
    AgentSession {
        id: AgentSessionId::new(),
        agent_id,
        channel: channel.into(),
        session_key: key.into(),
        title: key.into(),
        external_user: Some("+1".into()),
        created_at: at(second),
        updated_at: at(second),
    }
}

fn message(session: &AgentSession, content: &str, created: DateTime<Utc>) -> AgentMessage {
    AgentMessage {
        id: AgentMessageId::new(),
        agent_id: session.agent_id,
        session_id: session.id,
        role: AgentRole::Assistant,
        content: content.into(),
        tool_calls: vec![AgentToolCall {
            id: "c1".into(),
            name: "lookup".into(),
            arguments: "{}".into(),
        }],
        tool_call_id: None,
        name: None,
        model: Some("m".into()),
        tokens_in: 3,
        tokens_out: 4,
        error: None,
        created_at: created,
    }
}

async fn sessions(store: &impl Store) {
    let id = agent(store, "chats").await.id;
    let other = agent(store, "other").await.id;
    let first = store
        .find_or_create_agent_session(session(id, "web", "a", 1))
        .await
        .unwrap();
    let again = store
        .find_or_create_agent_session(session(id, "web", "a", 9))
        .await
        .unwrap();
    assert_eq!(first, again);
    let second = store
        .find_or_create_agent_session(session(id, "test", "a", 2))
        .await
        .unwrap();
    assert_missing(
        store
            .find_or_create_agent_session(session(AgentId::new(), "web", "a", 1))
            .await,
    );

    // Equal times keep insertion order; an earlier time sorts first.
    let messages = [
        message(&first, "one", at(5)),
        message(&first, "two", at(5)),
        message(&first, "zero", at(4)),
    ];
    for m in &messages {
        store.append_agent_message(m.clone()).await.unwrap();
    }
    assert_exists(store.append_agent_message(messages[0].clone()).await);
    let mut stray = message(&first, "x", at(99));
    stray.agent_id = other;
    assert_missing(store.append_agent_message(stray).await);
    let [one, two, zero] = messages;
    assert_eq!(
        store.list_agent_messages(id, first.id, None).await.unwrap(),
        [zero, one.clone(), two.clone()]
    );
    assert_eq!(
        store
            .list_agent_messages(id, first.id, Some(2))
            .await
            .unwrap(),
        [one.clone(), two]
    );
    assert!(
        store
            .list_agent_messages(other, first.id, None)
            .await
            .unwrap()
            .is_empty()
    );

    let mut filter = SessionFilter {
        channel: None,
        offset: 0,
        limit: 10,
    };
    let page = store.list_agent_sessions(id, &filter).await.unwrap();
    assert_eq!(page.total, 2);
    let views = page.sessions;
    assert_eq!(
        views.iter().map(|v| v.id).collect::<Vec<_>>(),
        [first.id, second.id]
    );
    let view = &views[0];
    assert_eq!(
        (view.message_count, view.tokens_in, view.tokens_out),
        (3, 9, 12)
    );
    assert_eq!((view.created_at, view.updated_at), (at(1), at(5)));
    assert_eq!(views[1].message_count, 0);
    // The total counts every match, whatever the page holds.
    for (channel, offset, limit, expected, total) in [
        (None, 0, 1, vec![first.id], 2),
        (None, 1, 10, vec![second.id], 2),
        (None, 5, 10, vec![], 2),
        (None, 0, 0, vec![], 2),
        (Some("test"), 0, 10, vec![second.id], 1),
        (Some("test"), 1, 10, vec![], 1),
        (Some("none"), 0, 10, vec![], 0),
    ] {
        filter.channel = channel.map(str::to_owned);
        (filter.offset, filter.limit) = (offset, limit);
        let page = store.list_agent_sessions(id, &filter).await.unwrap();
        let ids: Vec<_> = page.sessions.iter().map(|v| v.id).collect();
        assert_eq!((ids, page.total), (expected, total), "{filter:?}");
    }

    store
        .set_agent_message_error(one.id, "not sent")
        .await
        .unwrap();
    let listed = store.list_agent_messages(id, first.id, None).await.unwrap();
    assert_eq!(listed[1].error.as_deref(), Some("not sent"));
    assert_missing(
        store
            .set_agent_message_error(AgentMessageId::new(), "e")
            .await,
    );

    assert_eq!(
        store.get_agent_session(other, first.id).await.unwrap(),
        None
    );
    assert_missing(store.delete_agent_session(other, first.id).await);
    store.delete_agent_session(id, first.id).await.unwrap();
    assert_eq!(store.get_agent_session(id, first.id).await.unwrap(), None);
    assert!(
        store
            .list_agent_messages(id, first.id, None)
            .await
            .unwrap()
            .is_empty()
    );
    assert_missing(store.set_agent_message_error(one.id, "e").await);
}

fn day(month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, month, day).unwrap()
}

fn bucket(tokens_in: u64, tokens_out: u64, requests: u64) -> UsageBucket {
    UsageBucket {
        tokens_in,
        tokens_out,
        requests,
    }
}

async fn usage(store: &impl Store) {
    let id = agent(store, "usage").await.id;
    for (date, add) in [
        (day(1, 31), bucket(100, 100, 1)),
        (day(2, 1), bucket(1, 2, 1)),
        (day(2, 28), bucket(10, 20, 1)),
        (day(2, 28), bucket(5, 5, 2)),
        (day(3, 1), bucket(1000, 1000, 1)),
    ] {
        store.add_usage(id, date, add).await.unwrap();
    }
    let read = store.agent_usage(id, day(2, 28)).await.unwrap();
    assert_eq!(
        (read.today, read.month),
        (bucket(15, 25, 3), bucket(16, 27, 4))
    );
    let read = store.agent_usage(id, day(2, 2)).await.unwrap();
    assert_eq!(
        (read.today, read.month),
        (bucket(0, 0, 0), bucket(16, 27, 4))
    );
    // Huge provider counts are capped instead of overflowing.
    for _ in 0..2 {
        store
            .add_usage(id, day(4, 1), bucket(u64::MAX, 0, 1))
            .await
            .unwrap();
    }
    let read = store.agent_usage(id, day(4, 1)).await.unwrap();
    assert_eq!(read.month, bucket(2 * MAX_TOKENS, 0, 2));
    assert_missing(
        store
            .add_usage(AgentId::new(), day(1, 1), bucket(1, 1, 1))
            .await,
    );
}

async fn cascade(store: &impl Store) {
    let record = store.create_agent(full_agent("gone")).await.unwrap();
    let id = record.id;
    let channel_id = record.channels[0].id;
    let notes = file(id, "notes", 1);
    store
        .add_knowledge_file(notes.clone(), vec![chunk(&notes, 0, "apple")])
        .await
        .unwrap();
    let chat = store
        .find_or_create_agent_session(session(id, "web", "a", 1))
        .await
        .unwrap();
    let said = message(&chat, "hi", at(1));
    store.append_agent_message(said.clone()).await.unwrap();
    store
        .add_usage(id, day(1, 1), bucket(1, 1, 1))
        .await
        .unwrap();
    store
        .record_channel_event(channel_id, "e", at(1))
        .await
        .unwrap();
    store.set_schedule_last_fired(id, at(1)).await.unwrap();

    store.delete_agent(id).await.unwrap();
    assert_eq!(store.get_agent(id).await.unwrap(), None);
    assert_eq!(store.get_agent_channel(channel_id).await.unwrap(), None);
    assert!(store.list_knowledge_files(id).await.unwrap().is_empty());
    assert!(texts(store, id, "apple", 10).await.is_empty());
    assert_eq!(store.get_agent_session(id, chat.id).await.unwrap(), None);
    assert_eq!(
        store.agent_usage(id, day(1, 1)).await.unwrap().month,
        bucket(0, 0, 0)
    );
    assert_eq!(store.schedule_last_fired(id).await.unwrap(), None);
    assert_missing(store.set_agent_message_error(said.id, "e").await);
    assert_eq!(store.prune_channel_events(at(100)).await.unwrap(), 0);
    // The slug and IDs are free again.
    store.create_agent(record).await.unwrap();
}

async fn concurrency(store: Arc<impl Store>) {
    let record = agent(&*store, "race").await;
    let id = record.id;
    let web = channel(AgentChannelKind::Web);
    store
        .put_agent_channel(id, web.clone(), at(1))
        .await
        .unwrap();

    let saves = race(&store, |store, _| {
        let mut update = record.to_update();
        update.revision = 2;
        async move { store.update_agent(id, update, at(2)).await }
    })
    .await;
    assert_eq!(saves.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(
        saves
            .iter()
            .all(|r| matches!(r, Ok(_) | Err(StoreError::RevisionConflict { current: 3 })))
    );
    store
        .put_agent_channel(id, web.clone(), at(3))
        .await
        .unwrap();

    let channel_id = web.id;
    let new = race(&store, |store, _| async move {
        store.record_channel_event(channel_id, "e", at(3)).await
    })
    .await;
    assert_eq!(new.iter().filter(|r| **r == Ok(true)).count(), 1);

    let found = race(&store, |store, _| async move {
        store
            .find_or_create_agent_session(session(id, "web", "a", 1))
            .await
            .unwrap()
            .id
    })
    .await;
    assert!(found.iter().all(|session| *session == found[0]));

    let added = race(&store, |store, _| async move {
        store.add_usage(id, day(1, 1), bucket(1, 1, 1)).await
    })
    .await;
    let total = added.len() as u64;
    assert!(added.iter().all(Result::is_ok));
    assert_eq!(
        store.agent_usage(id, day(1, 1)).await.unwrap().today,
        bucket(total, total, total)
    );
}

/// Agents, their parts and state, knowledge search, sessions, usage, and races.
pub async fn agents<S, F, Fut>(make: &F)
where
    S: Store,
    F: Fn() -> Fut,
    Fut: Future<Output = S>,
{
    records(&make().await).await;
    parts(&make().await).await;
    events_and_schedule(&make().await).await;
    knowledge(&make().await).await;
    sessions(&make().await).await;
    usage(&make().await).await;
    cascade(&make().await).await;
    concurrency(Arc::new(make().await)).await;
}
