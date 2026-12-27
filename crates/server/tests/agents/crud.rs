use axum::http::{Method, StatusCode};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ironpipe_server::AgentChangeKind;
use serde_json::{Value, json};

use crate::support::{TestApp, id, model, requests, say};

#[tokio::test]
async fn create_uses_defaults_and_unique_slugs_and_announces_changes() {
    let app = TestApp::new().await;
    let mut changes = app.state.subscribe_agent_changes();
    let first = app
        .api(
            Method::POST,
            "/api/agents",
            Some(json!({ "name": " Support Bot " })),
        )
        .await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.text);
    let first = first.json;
    assert_eq!(first["name"], "Support Bot");
    assert_eq!(first["slug"], "support-bot");
    assert_eq!(first["revision"], 1);
    assert_eq!(first["model"]["primary"], Value::Null);
    assert_eq!(first["memory"], json!({ "enabled": true, "limit": 20 }));
    assert_eq!(first["channels"], json!([]));
    assert_eq!(first["tools"], json!([]));
    assert_eq!(first["knowledge"], json!([]));
    assert_eq!(
        first["usage"]["month"],
        json!({ "tokens_in": 0, "tokens_out": 0, "requests": 0 })
    );
    assert_eq!(app.agent("Support bot").await["slug"], "support-bot-2");
    assert_eq!(app.get("/api/agents").await.as_array().unwrap().len(), 2);

    let change = changes.recv().await.unwrap();
    assert_eq!(
        (change.agent_id.to_string(), change.kind),
        (id(&first).to_owned(), AgentChangeKind::Created)
    );

    for body in [json!({ "name": "x", "extra": 1 }), json!({})] {
        let reply = app.api(Method::POST, "/api/agents", Some(body)).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.text);
    }
    let empty = app
        .api(Method::POST, "/api/agents", Some(json!({ "name": " " })))
        .await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(empty.issue_paths(), ["name"]);
}

#[tokio::test]
async fn update_checks_revision_and_references_and_keeps_ids() {
    let app = TestApp::new().await;
    let bearer = app.credential("bearer", json!({ "token": "t" })).await;
    app.agent("Taken").await;
    let agent = app.agent("Helper").await;

    let mut bad = agent.clone();
    let missing = "01890000-0000-7000-8000-000000000000";
    bad["slug"] = json!("taken");
    bad["model"]["primary"] = json!({ "credential_id": bearer, "model": "m" });
    bad["web_search"] = json!({ "enabled": true, "credential_id": missing, "max_results": 5 });
    bad["schedule"] = json!({ "enabled": true, "cron": "nonsense", "prompt": "go" });
    bad["channels"] = json!([
        { "kind": "whatsapp_cloud", "enabled": true, "config": { "credential_id": bearer } },
        { "kind": "whatsapp_cloud", "enabled": true, "config": { "credential_id": bearer } },
    ]);
    bad["tools"] = json!([
        { "kind": "workflow", "name": "Bad Name", "workflow_id": missing, "enabled": true },
    ]);
    let reply = app.save(&bad).await;
    assert_eq!(
        reply.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        reply.text
    );
    let paths = reply.issue_paths();
    for path in [
        "slug",
        "model.primary.credential_id",
        "web_search.credential_id",
        "schedule.cron",
        "channels[0].config.credential_id",
        "channels[1].kind",
        "tools[0].name",
        "tools[0].workflow_id",
    ] {
        assert!(paths.contains(&path), "{path} in {paths:?}");
    }

    let mut unknown = agent.clone();
    unknown["memory"]["extra"] = json!(1);
    assert_eq!(app.save(&unknown).await.issue_paths(), ["memory.extra"]);

    let mut change = agent.clone();
    change["channels"] = json!([{ "kind": "api", "enabled": true, "config": {} }]);
    let saved = app.save(&change).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    assert_eq!(saved.json["revision"], 2);
    let channel = saved.json["channels"][0]["id"].clone();
    assert_eq!(
        app.save(&saved.json).await.json["channels"][0]["id"],
        channel
    );

    let stale = app.save(&agent).await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.json["error"]["code"], "revision_conflict");
    assert!(
        stale.text.contains("current revision is 3"),
        "{}",
        stale.text
    );
}

#[tokio::test]
async fn delete_removes_the_agent_and_everything_under_it() {
    let app = TestApp::new().await;
    let server = model(vec![say("hi")]).await;
    let agent = app.ready_agent(&server).await;
    let base = format!("/api/agents/{}", id(&agent));
    app.api(
        Method::POST,
        &format!("{base}/chat"),
        Some(json!({ "message": "hello" })),
    )
    .await;
    let deleted = app.api(Method::DELETE, &base, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    for path in [
        base.clone(),
        format!("{base}/sessions"),
        format!("{base}/knowledge"),
    ] {
        assert_eq!(
            app.api(Method::GET, &path, None).await.status,
            StatusCode::NOT_FOUND
        );
    }
    let anonymous = app.send(Method::GET, "/api/agents", &[], None).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
}

async fn upload(app: &TestApp, base: &str, name: &str, bytes: &[u8]) -> crate::support::Reply {
    let body = json!({ "filename": name, "content_base64": STANDARD.encode(bytes) });
    app.api(Method::POST, &format!("{base}/knowledge"), Some(body))
        .await
}

#[tokio::test]
async fn knowledge_is_converted_searched_limited_and_deleted() {
    let app = TestApp::new().await;
    let server = model(vec![say("ok")]).await;
    let agent = app.ready_agent(&server).await;
    let base = format!("/api/agents/{}", id(&agent));

    let csv = upload(
        &app,
        &base,
        "stock.csv",
        b"item,colour\nzebrafish,striped\n",
    )
    .await;
    assert_eq!(csv.status, StatusCode::CREATED, "{}", csv.text);
    assert_eq!(csv.json["format"], "csv");
    assert_eq!(csv.json["name"], "stock");
    let file = format!("{base}/knowledge/{}", id(&csv.json));
    let content = app.get(&file).await;
    assert!(
        content["markdown"]
            .as_str()
            .unwrap()
            .contains("| zebrafish | striped |"),
        "{content}"
    );
    assert_eq!(app.get(&base).await["knowledge"][0]["id"], csv.json["id"]);

    app.api(
        Method::POST,
        &format!("{base}/chat"),
        Some(json!({ "message": "zebrafish?" })),
    )
    .await;
    let prompt = requests(&server).await[0]["messages"][0]["content"].to_string();
    assert!(prompt.contains("striped"), "{prompt}");

    let large = vec![b'a'; 2 * 1024 * 1024 + 1];
    for (name, bytes, path) in [
        ("run.exe", b"x".as_slice(), "filename"),
        ("bad.docx", b"not a zip", "filename"),
        ("empty.txt", b"  ", "content_base64"),
        ("large.txt", &large, "content_base64"),
    ] {
        let reply = upload(&app, &base, name, bytes).await;
        assert_eq!(
            reply.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{name}: {}",
            reply.text
        );
        assert_eq!(reply.issue_paths(), [path], "{name}");
    }
    let invalid = app
        .api(
            Method::POST,
            &format!("{base}/knowledge"),
            Some(json!({ "filename": "a.txt", "content_base64": "***" })),
        )
        .await;
    assert_eq!(invalid.issue_paths(), ["content_base64"]);

    for number in 1..20 {
        let reply = upload(&app, &base, &format!("{number}.txt"), b"text").await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text);
    }
    let extra = upload(&app, &base, "21.txt", b"text").await;
    assert_eq!(extra.status, StatusCode::UNPROCESSABLE_ENTITY);

    let deleted = app.api(Method::DELETE, &file, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    for method in [Method::GET, Method::DELETE] {
        assert_eq!(
            app.api(method, &file, None).await.status,
            StatusCode::NOT_FOUND
        );
    }
}

#[tokio::test]
async fn total_knowledge_size_is_limited() {
    let app = TestApp::new().await;
    let agent = app.agent("Helper").await;
    let base = format!("/api/agents/{}", id(&agent));
    let file = "word ".repeat(2 * 1024 * 1024 / 5);
    for number in 0..10 {
        let reply = upload(&app, &base, &format!("{number}.txt"), file.as_bytes()).await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text);
    }
    let over = upload(&app, &base, "over.txt", file.as_bytes()).await;
    assert_eq!(over.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(over.text.contains("20 MiB"), "{}", over.text);
}
