//! Tests for the HTTP Request step.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use ironpipe_core::{
    ChildRun, Credential, CredentialId, Item, LogLevel, MAIN_PORT, Node, NodeContext, NodeError,
    NodeOutcome, NodeSpec, ParamKind, PortMap, RunInfo, Secret, TriggerResponse, WorkflowId,
    testkit::FakeContext,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use url::Url;
use wiremock::{
    Mock, MockServer, Request, Respond, ResponseTemplate,
    matchers::{method as match_method, path},
};

use super::*;

const MAIN: &str = MAIN_PORT;

fn node() -> HttpNode {
    HttpNode::new()
}

fn spec(params: Value) -> NodeSpec {
    NodeSpec::new("call", "action.http").with_params(params)
}

fn item(value: Value) -> Item {
    serde_json::from_value(json!({ "json": value })).unwrap()
}

fn input(items: Vec<Item>) -> PortMap {
    PortMap::from([(MAIN.to_owned(), items)])
}

fn context(params: Value, items: Vec<Item>) -> FakeContext {
    let node = HttpNode::new();
    FakeContext::builder(spec(params))
        .descriptor(node.descriptor())
        .items(items)
        .build()
}

/// A context whose HTTP client is the shared client the engine would provide.
fn context_with_client(params: Value, items: Vec<Item>) -> OverrideContext {
    OverrideContext::new(context(params, items))
        .with_client(build_client(false).expect("the shared client builds"))
}

fn credential(kind: &str, fields: &[(&str, &str)]) -> (Credential, String) {
    let id = CredentialId::new();
    let credential = Credential {
        id,
        name: "Test credential".into(),
        credential_type: kind.into(),
        fields: fields
            .iter()
            .map(|(key, value)| ((*key).to_owned(), Secret::new(*value)))
            .collect(),
    };
    (credential, id.to_string())
}

async fn run_with(ctx: &dyn NodeContext, items: Vec<Item>) -> Result<Vec<Item>, NodeError> {
    let outcome = node().execute(ctx, input(items)).await?;
    match outcome {
        NodeOutcome::Output(mut ports) => Ok(ports.remove(MAIN).unwrap_or_default()),
        NodeOutcome::Suspend(_) => panic!("the HTTP step does not suspend"),
    }
}

/// A context that can replace the HTTP client or the cancellation token.
struct OverrideContext {
    inner: FakeContext,
    client: Option<reqwest::Client>,
    cancel: Option<CancellationToken>,
}

impl OverrideContext {
    fn new(inner: FakeContext) -> Self {
        Self {
            inner,
            client: None,
            cancel: None,
        }
    }

    fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = Some(client);
        self
    }

    fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = Some(cancel);
        self
    }
}

#[async_trait]
impl NodeContext for OverrideContext {
    fn run(&self) -> &RunInfo {
        self.inner.run()
    }

    fn node(&self) -> &NodeSpec {
        self.inner.node()
    }

    async fn params(&self, item_index: usize) -> Result<Value, NodeError> {
        self.inner.params(item_index).await
    }

    async fn credential(&self, id: &str) -> Result<Credential, NodeError> {
        self.inner.credential(id).await
    }

    async fn run_script(
        &self,
        source: &str,
        item_index: Option<usize>,
    ) -> Result<Value, NodeError> {
        self.inner.run_script(source, item_index).await
    }

    async fn run_workflow(
        &self,
        id: WorkflowId,
        items: Vec<Item>,
        wait: bool,
    ) -> Result<ChildRun, NodeError> {
        self.inner.run_workflow(id, items, wait).await
    }

    async fn respond(&self, response: TriggerResponse) -> Result<(), NodeError> {
        self.inner.respond(response).await
    }

    async fn resume_url(&self) -> Result<String, NodeError> {
        self.inner.resume_url().await
    }

    fn chat_store(&self) -> &dyn ironpipe_core::store::ChatStore {
        self.inner.chat_store()
    }

    fn http(&self) -> &reqwest::Client {
        self.client.as_ref().unwrap_or_else(|| self.inner.http())
    }

    fn stream_text(&self, text: &str) {
        self.inner.stream_text(text);
    }

    fn log(&self, level: LogLevel, message: &str) {
        self.inner.log(level, message);
    }

    fn cancelled(&self) -> &CancellationToken {
        self.cancel
            .as_ref()
            .unwrap_or_else(|| self.inner.cancelled())
    }
}

fn field<'a>(descriptor: &'a NodeDescriptor, key: &str) -> &'a ParamField {
    descriptor
        .params
        .iter()
        .find(|field| field.key == key)
        .unwrap_or_else(|| panic!("missing field {key}"))
}

#[test]
fn descriptor_shows_authentication_and_body_fields_by_selection() {
    let mut registry = NodeRegistry::new();
    register(&mut registry);
    let node = registry.get("action.http", 1).unwrap();
    let descriptor = node.descriptor();
    assert_eq!(descriptor.name, "HTTP Request");
    assert_eq!(descriptor.group, NodeGroup::Action);
    assert_eq!(descriptor.inputs, ["main"]);
    assert!(!descriptor.safe_to_repeat);
    assert_eq!(node.outputs(&json!({})), ["main"]);

    let ParamKind::Select(methods) = &field(descriptor, "method").kind else {
        panic!("method must be a select");
    };
    assert_eq!(methods.len(), 7);
    assert_eq!(field(descriptor, "method").default, json!("GET"));
    assert!(field(descriptor, "url").required);
    assert!(field(descriptor, "url").expressions);
    assert_eq!(field(descriptor, "query").kind, ParamKind::KeyValue);
    assert_eq!(field(descriptor, "headers").kind, ParamKind::KeyValue);
    assert!(field(descriptor, "headers").expressions);

    let ParamKind::Select(auth) = &field(descriptor, "auth_type").kind else {
        panic!("auth_type must be a select");
    };
    let values: Vec<&str> = auth.iter().map(|option| option.value).collect();
    assert_eq!(values, ["none", "basic", "bearer", "header"]);
    assert_eq!(
        field(descriptor, "auth_basic").kind,
        ParamKind::Credential("basic")
    );
    assert_eq!(
        field(descriptor, "auth_bearer").kind,
        ParamKind::Credential("bearer")
    );
    assert_eq!(
        field(descriptor, "auth_header").kind,
        ParamKind::Credential("header")
    );
    for (key, kind) in [
        ("auth_basic", "basic"),
        ("auth_bearer", "bearer"),
        ("auth_header", "header"),
    ] {
        let auth_field = field(descriptor, key);
        assert!(auth_field.required, "{key}");
        assert!(!auth_field.expressions, "{key}");
        let show = auth_field.show_when.as_ref().unwrap();
        assert_eq!(show.key, "auth_type");
        assert_eq!(show.equals, vec![json!(kind)]);
    }

    let body = field(descriptor, "body_type");
    let ParamKind::Select(body_options) = &body.kind else {
        panic!("body_type must be a select");
    };
    let values: Vec<&str> = body_options.iter().map(|option| option.value).collect();
    assert_eq!(values, ["none", "json", "form", "text"]);
    assert_eq!(
        field(descriptor, "body_json")
            .show_when
            .as_ref()
            .unwrap()
            .equals,
        vec![json!("json")]
    );
    assert_eq!(field(descriptor, "body_form").kind, ParamKind::KeyValue);
    assert_eq!(field(descriptor, "body_text").kind, ParamKind::LongText);
    assert_eq!(
        field(descriptor, "content_type").default,
        json!("text/plain")
    );
    assert_eq!(
        field(descriptor, "content_type")
            .show_when
            .as_ref()
            .unwrap()
            .equals,
        vec![json!("text")]
    );

    assert_eq!(field(descriptor, "timeout_ms").kind, ParamKind::Duration);
    assert_eq!(field(descriptor, "timeout_ms").default, json!(30_000));
    assert_eq!(field(descriptor, "redirect").default, json!("follow"));
    assert_eq!(field(descriptor, "max_redirects").default, json!(5));
    assert_eq!(
        field(descriptor, "max_response_bytes").default,
        json!(5 * 1024 * 1024)
    );
    assert_eq!(field(descriptor, "mode").default, json!("all"));
    assert_eq!(field(descriptor, "concurrency").default, json!(4));
    assert_eq!(
        field(descriptor, "concurrency")
            .show_when
            .as_ref()
            .unwrap()
            .equals,
        vec![json!("each")]
    );
    assert_eq!(field(descriptor, "include_status").default, json!(false));
    assert_eq!(field(descriptor, "include_headers").default, json!(false));
}

#[test]
fn validation_reports_missing_and_invalid_parameters() {
    let node = node();
    let issues = node.validate(&json!({}));
    assert!(issues.iter().any(|issue| issue.path == "url"), "{issues:?}");

    let issues = node.validate(&json!({
        "method": "TRACE",
        "url": "ftp://example.com/file",
        "auth_type": "basic",
        "body_type": "form",
        "body_form": [{ "name": "", "value": "x" }],
        "response_type": "xml",
        "mode": "some",
        "concurrency": 0,
        "timeout_ms": 0,
        "redirect": "sometimes",
        "max_redirects": 21,
        "max_response_bytes": 0,
        "headers": [{ "name": "X-Test", "value": ["not scalar"] }],
    }));
    let paths: Vec<&str> = issues.iter().map(|issue| issue.path.as_str()).collect();
    for expected in [
        "method",
        "url",
        "auth_basic",
        "body_form[0].name",
        "response_type",
        "mode",
        "concurrency",
        "timeout_ms",
        "redirect",
        "max_redirects",
        "max_response_bytes",
        "headers[0].value",
    ] {
        assert!(paths.contains(&expected), "missing {expected} in {paths:?}");
    }
    assert!(
        !issues
            .iter()
            .any(|issue| issue.message.contains("not scalar"))
    );

    let issues = node.validate(&json!({
        "url": "https://example.com/items",
        "method": "post",
        "auth_type": "bearer",
        "auth_bearer": "cred-1",
        "body_type": "text",
        "body_text": "hello",
        "response_type": "auto",
        "mode": "each",
        "concurrency": 16,
        "timeout_ms": 1,
        "redirect": "none",
        "max_redirects": 20,
        "max_response_bytes": 1,
        "include_status": true,
        "include_headers": false,
    }));
    assert!(issues.is_empty(), "{issues:?}");

    let issues = node.validate(&json!({ "url": "http://user:pass@example.com/" }));
    assert!(issues.iter().any(|issue| issue.path == "url"), "{issues:?}");

    let issues = node.validate(&json!({ "url": 42, "headers": "nope" }));
    assert!(issues.iter().any(|issue| issue.path == "url"), "{issues:?}");
    assert!(
        issues.iter().any(|issue| issue.path == "headers"),
        "{issues:?}"
    );

    // Not an object must not panic.
    assert!(node.validate(&json!("oops")).is_empty());
    assert!(node.validate(&json!(null)).is_empty());
}

// ---------------------------------------------------------------------------
// Blocking
// ---------------------------------------------------------------------------

#[test]
fn blocking_classifies_ipv4_ipv6_mapped_and_embedded_addresses() {
    let blocked = [
        "0.0.0.0",
        "10.1.2.3",
        "100.64.0.1",
        "127.0.0.1",
        "127.1.2.3",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.255.255",
        "192.0.0.1",
        "192.0.2.10",
        "192.168.1.1",
        "198.18.0.1",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "fc00::1",
        "fd12:3456::1",
        "fe80::1",
        "ff02::1",
        "2001:db8::1",
        "64:ff9b::7f00:1",
        "2002:7f00:1::1",
        "2002:0a00:0001::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "::ffff:0:127.0.0.1",
        "::ffff:0:10.0.0.1",
        "::ffff:169.254.169.254",
        "::127.0.0.1",
    ];
    for text in blocked {
        let ip: IpAddr = text.parse().unwrap();
        assert!(client::is_blocked_ip(ip), "{text} should be blocked");
    }
    let allowed = [
        "1.1.1.1",
        "8.8.8.8",
        "93.184.216.34",
        "172.15.255.255",
        "172.32.0.1",
        "100.63.255.255",
        "100.128.0.1",
        "::ffff:8.8.8.8",
        "::ffff:0:8.8.8.8",
        "2606:2800:220:1:248:1893:25c8:1946",
    ];
    for text in allowed {
        let ip: IpAddr = text.parse().unwrap();
        assert!(!client::is_blocked_ip(ip), "{text} should be allowed");
    }
    assert!(client::is_blocked_ip(IpAddr::V4(Ipv4Addr::new(
        127, 0, 0, 1
    ))));
    assert!(client::is_blocked_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
}

#[test]
fn blocking_keeps_only_public_addresses_from_mixed_dns_answers() {
    let public: SocketAddr = "93.184.216.34:0".parse().unwrap();
    let other_public: SocketAddr = "[2606:2800:220:1:248:1893:25c8:1946]:0".parse().unwrap();
    let private: SocketAddr = "10.0.0.1:0".parse().unwrap();
    let mapped: SocketAddr = "[::ffff:127.0.0.1]:0".parse().unwrap();
    let loopback: SocketAddr = "127.0.0.1:0".parse().unwrap();

    let allowed =
        client::allowed_addresses([private, public, mapped, other_public, loopback]).unwrap();
    assert_eq!(allowed, vec![public, other_public]);
    assert!(client::allowed_addresses([private, mapped]).is_err());
    assert!(client::allowed_addresses([]).is_err());
}

#[tokio::test]
async fn blocking_client_refuses_literal_addresses_in_unusual_notations() {
    let server = MockServer::start().await;
    Mock::given(match_method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("reached"))
        .mount(&server)
        .await;
    let port = server.address().port();
    let client = build_client(true).unwrap();

    let urls = [
        format!("http://127.0.0.1:{port}/direct"),
        format!("http://2130706433:{port}/decimal"),
        format!("http://0x7f000001:{port}/hex"),
        format!("http://0177.0.0.1:{port}/octal"),
        format!("http://127.1:{port}/short"),
        format!("http://[::ffff:127.0.0.1]:{port}/mapped"),
        format!("http://[::ffff:7f00:1]:{port}/mapped-hex"),
        format!("http://[::1]:{port}/v6"),
        format!("http://0.0.0.0:{port}/unspecified"),
    ];
    for url in &urls {
        let error = client.get(url).send().await.unwrap_err();
        assert!(
            client::is_blocked_error(&error),
            "{url} should be blocked, got {error}"
        );
        assert!(
            error.to_string().to_lowercase().contains("private")
                || format!("{error:?}").to_lowercase().contains("private")
                || client::is_blocked_error(&error),
            "{url}: {error}"
        );
    }
    assert!(
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty(),
        "blocked requests must not reach the server"
    );

    // The blocking client refuses host names that resolve to private addresses too.
    let error = client
        .get(format!("http://localhost:{port}/name"))
        .send()
        .await
        .unwrap_err();
    assert!(client::is_blocked_error(&error), "{error}");
    assert!(
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty()
    );
}

#[tokio::test]
async fn unblocked_client_reaches_local_servers() {
    let server = MockServer::start().await;
    Mock::given(match_method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&server)
        .await;
    let client = build_client(false).unwrap();
    let response = client
        .get(format!("http://127.0.0.1:{}/", server.address().port()))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let error = client
        .get(format!("http://localhost:{}/", server.address().port()))
        .send()
        .await
        .unwrap();
    assert_eq!(error.status(), 200);
}

#[tokio::test]
async fn blocking_client_blocks_a_redirect_target_before_connecting() {
    // The initial address is a public literal so the request is not refused; the redirect
    // points at a private address, which the blocking client refuses on the next hop.
    let server = MockServer::start().await;
    let client = build_client(true).unwrap();
    let current: Url = "http://93.184.216.34/start".parse().unwrap();
    let mut method = Method::GET;
    let mut headers = HeaderMap::new();
    let location = HeaderValue::from_str(&format!(
        "http://127.0.0.1:{}/private",
        server.address().port()
    ))
    .unwrap();
    let (next, drop_body) = next_hop(
        &current,
        &location,
        StatusCode::FOUND,
        &mut method,
        &mut headers,
        &[],
    )
    .unwrap();
    assert!(!drop_body);
    let error = send_hop(
        &client,
        &CancellationToken::new(),
        &method,
        &next,
        &headers,
        None,
        Duration::from_secs(1),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "blocked_network");
    assert!(
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty(),
        "the blocked redirect target must not be contacted"
    );

    // The same check through the step's request loop: a mixed-hostname redirect is also
    // refused by the blocking client's resolver.
    let location = HeaderValue::from_str(&format!(
        "http://localhost:{}/private",
        server.address().port()
    ))
    .unwrap();
    let (next, _) = next_hop(
        &current,
        &location,
        StatusCode::FOUND,
        &mut method,
        &mut headers,
        &[],
    )
    .unwrap();
    let error = send_hop(
        &client,
        &CancellationToken::new(),
        &method,
        &next,
        &headers,
        None,
        Duration::from_secs(1),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "blocked_network");
    assert!(
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty()
    );
}

#[tokio::test]
async fn blocking_client_refuses_a_step_request_to_a_private_address() {
    let server = MockServer::start().await;
    Mock::given(match_method("GET"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let url = format!("http://127.0.0.1:{}/", server.address().port());
    let ctx = OverrideContext::new(context(json!({ "url": url }), vec![item(json!({}))]))
        .with_client(build_client(true).unwrap());
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    assert_eq!(error.code, "blocked_network");
    assert!(!error.retryable);
    assert!(
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty()
    );
}

// ---------------------------------------------------------------------------
// cURL import
// ---------------------------------------------------------------------------

fn import(command: &str) -> Value {
    import_curl(command).unwrap()
}

fn curl_error(command: &str) -> CurlImportError {
    import_curl(command).unwrap_err()
}

#[test]
fn curl_import_parses_method_url_and_headers() {
    let params = import("curl https://api.example.com/items?page=2");
    assert_eq!(params["method"], "GET");
    assert_eq!(params["url"], "https://api.example.com/items?page=2");
    assert_eq!(params["body_type"], "none");
    assert_eq!(params["redirect"], "none");
    assert_eq!(params["auth_type"], "none");
    assert_eq!(params["query"], json!([]));
    assert_eq!(params["headers"], json!([]));

    let params = import(
        "curl -X PATCH 'https://api.example.com/items/1' -H 'Accept: application/json' -H \"X-Trace: abc\"",
    );
    assert_eq!(params["method"], "PATCH");
    assert_eq!(
        params["headers"],
        json!([
            { "name": "Accept", "value": "application/json" },
            { "name": "X-Trace", "value": "abc" }
        ])
    );
}

#[test]
fn curl_import_handles_quotes_escapes_and_line_continuations() {
    let command = "curl 'https://api.example.com/notes' \\\n  -H \"X-Note: say \\\"hi\\\"\" \\\n  -H \"X-Single: it's\" \\\n  --data-raw 'line one'";
    let params = import(command);
    assert_eq!(params["url"], "https://api.example.com/notes");
    assert_eq!(
        params["headers"],
        json!([
            { "name": "X-Note", "value": "say \"hi\"" },
            { "name": "X-Single", "value": "it's" }
        ])
    );
    assert_eq!(params["body_type"], "text");
    assert_eq!(params["body_text"], "line one");
    assert_eq!(params["content_type"], "application/x-www-form-urlencoded");

    // Double-quoted values keep spaces; tokens split on spaces outside quotes.
    let params = import("curl --url \"https://example.com/a path\" -A 'Test Agent'");
    assert_eq!(params["url"], "https://example.com/a path");
    assert_eq!(
        params["headers"],
        json!([{ "name": "User-Agent", "value": "Test Agent" }])
    );

    // Windows-style line continuations and literal backslashes inside single quotes.
    let params = import("curl https://example.com/w \\\r\n  -H 'X-Path: C:\\temp'");
    assert_eq!(params["url"], "https://example.com/w");
    assert_eq!(params["headers"][0]["value"], "C:\\temp");

    // A backslash-newline inside single quotes is literal, so the command is malformed.
    assert!(
        curl_error("curl https://example.com/ -H 'a \\\n b'")
            .message
            .contains("Name: value")
    );
}

#[test]
fn curl_import_builds_json_form_and_text_bodies() {
    let params = import(
        "curl https://example.com/json -H 'Content-Type: application/json' -d '{\"name\": \"Ana\", \"tags\": [1, 2]}'",
    );
    assert_eq!(params["method"], "POST");
    assert_eq!(params["body_type"], "json");
    assert_eq!(
        params["body_json"],
        json!({ "name": "Ana", "tags": [1, 2] })
    );

    let params = import("curl https://example.com/form -d 'tag=a&tag=b&name=Ana+L'");
    assert_eq!(params["method"], "POST");
    assert_eq!(params["body_type"], "form");
    assert_eq!(
        params["body_form"],
        json!([
            { "name": "tag", "value": "a" },
            { "name": "tag", "value": "b" },
            { "name": "name", "value": "Ana L" }
        ])
    );

    let params = import(
        "curl https://example.com/text -H 'Content-Type: text/csv' --data-binary 'a,b\\nc,d'",
    );
    assert_eq!(params["body_type"], "text");
    assert_eq!(params["body_text"], "a,b\\nc,d");
    assert_eq!(params["content_type"], "text/csv");

    let params = import("curl --json '{\"ok\": true}' https://example.com/json2");
    assert_eq!(params["method"], "POST");
    assert_eq!(params["body_type"], "json");
    assert_eq!(params["body_json"], json!({ "ok": true }));

    let params = import("curl https://example.com/guess -d '{\"a\": 1}'");
    assert_eq!(params["body_type"], "json");
    assert_eq!(params["body_json"], json!({ "a": 1 }));
}

#[test]
fn curl_import_handles_redirects_timeouts_include_and_multiple_shorts() {
    let params = import("curl -sSLi --max-redirs 3 -m 2.5 https://example.com/");
    assert_eq!(params["redirect"], "follow");
    assert_eq!(params["max_redirects"], 3);
    assert_eq!(params["timeout_ms"], 2500);
    assert_eq!(params["include_status"], true);
    assert_eq!(params["include_headers"], true);

    let params = import("curl -I https://example.com/");
    assert_eq!(params["method"], "HEAD");

    let params = import("curl -G -d 'a=1&b=2' https://example.com/");
    assert_eq!(params["method"], "GET");
    assert_eq!(params["body_type"], "none");
    assert_eq!(
        params["query"],
        json!([
            { "name": "a", "value": "1" },
            { "name": "b", "value": "2" }
        ])
    );

    let params = import("curl --url https://example.com/ -XPOST -H 'X-A: 1'");
    assert_eq!(params["method"], "POST");
    assert_eq!(params["headers"][0]["name"], "X-A");

    let params = import("curl --location --data-urlencode 'note=hello world' https://example.com/");
    assert_eq!(params["redirect"], "follow");
    assert_eq!(params["body_type"], "form");
    assert_eq!(
        params["body_form"],
        json!([{ "name": "note", "value": "hello world" }])
    );

    let params = import("curl https://example.com/ -H 'Accept:' -H 'X-Keep: yes'");
    assert_eq!(
        params["headers"],
        json!([{ "name": "X-Keep", "value": "yes" }])
    );
}

#[test]
fn curl_import_rejects_secrets_and_files_without_value_text() {
    let error = curl_error("curl -u alice:s3cret https://example.com/");
    assert!(error.message.contains("credential"), "{}", error.message);
    assert!(!error.message.contains("alice"), "{}", error.message);
    assert!(!error.message.contains("s3cret"), "{}", error.message);

    let error = curl_error("curl -H 'Authorization: Bearer top-secret-token' https://example.com/");
    assert!(error.message.contains("credential"), "{}", error.message);
    assert!(
        !error.message.contains("top-secret-token"),
        "{}",
        error.message
    );

    let error = curl_error("curl --oauth2-bearer secret-token https://example.com/");
    assert!(!error.message.contains("secret-token"), "{}", error.message);

    let error = curl_error("curl -b 'session=secret-cookie' https://example.com/");
    assert!(
        !error.message.contains("secret-cookie"),
        "{}",
        error.message
    );

    let error = curl_error("curl -d @/etc/passwd https://example.com/");
    assert!(error.message.contains("file"), "{}", error.message);
    assert!(!error.message.contains("/etc/passwd"), "{}", error.message);

    let error = curl_error("curl https://alice:hunter2@example.com/");
    assert!(error.message.contains("credential"), "{}", error.message);
    assert!(!error.message.contains("alice"), "{}", error.message);
    assert!(!error.message.contains("hunter2"), "{}", error.message);

    let error = curl_error("curl --insecure https://example.com/");
    assert!(error.message.contains("TLS"), "{}", error.message);

    let error = curl_error("curl -F 'field=value' https://example.com/");
    assert!(error.message.contains("Multipart"), "{}", error.message);
}

#[test]
fn curl_import_reports_malformed_commands() {
    assert!(
        curl_error("wget https://example.com/")
            .message
            .contains("curl")
    );
    assert!(curl_error("   ").message.contains("curl"));
    assert!(
        curl_error("curl 'https://example.com/")
            .message
            .contains("quote")
    );
    assert!(curl_error("curl").message.contains("URL"));
    assert!(curl_error("curl not-a-url").message.contains("URL"));
    assert!(
        curl_error("curl ftp://example.com/")
            .message
            .contains("http")
    );
    assert!(
        curl_error("curl https://example.com/ -H 'NoColon'")
            .message
            .contains("Name: value")
    );
    assert!(
        curl_error("curl https://example.com/ -H 'Bad Name: x'")
            .message
            .contains("name")
    );
    assert!(
        curl_error("curl https://example.com/ -X")
            .message
            .contains("-X")
    );
    assert!(
        curl_error("curl https://example.com/ --unknown-flag x")
            .message
            .contains("--unknown-flag")
    );
    assert!(
        curl_error("curl https://example.com/ --json '{bad json'")
            .message
            .contains("JSON")
    );
    assert!(
        curl_error("curl -m nope https://example.com/")
            .message
            .contains("seconds")
    );
    assert!(
        curl_error("curl -m 0 https://example.com/")
            .message
            .contains("longer than zero")
    );
    assert!(
        curl_error("curl -X PROPFIND https://example.com/")
            .message
            .contains("PROPFIND")
    );
}

// ---------------------------------------------------------------------------
// Requests and responses
// ---------------------------------------------------------------------------

fn header_text<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .headers
        .get(name)
        .and_then(|value| value.to_str().ok())
}

#[tokio::test]
async fn methods_query_repeated_headers_and_json_body_are_sent() {
    let server = MockServer::start().await;
    Mock::given(match_method("POST"))
        .and(path("/items"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 7 })))
        .mount(&server)
        .await;
    let url = format!("{}/items?fixed=1", server.uri());
    let params = json!({
        "method": "POST",
        "url": url,
        "query": [
            { "name": "tag", "value": "a" },
            { "name": "tag", "value": "b" },
        ],
        "headers": [
            { "name": "X-Trace", "value": "t1" },
            { "name": "X-Trace", "value": "t2" },
        ],
        "body_type": "json",
        "body_json": { "name": "Ana" },
    });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": { "id": 7 } }))]);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.url.query(), Some("fixed=1&tag=a&tag=b"));
    let traces: Vec<&str> = request
        .headers
        .get_all("x-trace")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect();
    assert_eq!(traces, vec!["t1", "t2"]);
    assert_eq!(
        header_text(request, "content-type"),
        Some("application/json")
    );
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body, json!({ "name": "Ana" }));
}

#[tokio::test]
async fn every_body_type_is_encoded() {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&server)
        .await;

    let cases = [
        (
            json!({
                "url": format!("{}/form", server.uri()),
                "body_type": "form",
                "body_form": [
                    { "name": "tag", "value": "a" },
                    { "name": "tag", "value": "b" },
                    { "name": "name", "value": "Ana L" },
                ],
            }),
            "CHECK_FORM",
        ),
        (
            json!({
                "method": "PUT",
                "url": format!("{}/text", server.uri()),
                "body_type": "text",
                "body_text": "hello, world",
                "content_type": "text/csv",
            }),
            "CHECK_TEXT",
        ),
        (
            json!({
                "method": "POST",
                "url": format!("{}/text-header", server.uri()),
                "headers": [{ "name": "Content-Type", "value": "application/xml" }],
                "body_type": "text",
                "body_text": "<a/>",
                "content_type": "text/plain",
            }),
            "CHECK_TEXT_HEADER",
        ),
        (
            json!({
                "method": "DELETE",
                "url": format!("{}/none", server.uri()),
                "body_type": "none",
            }),
            "CHECK_NONE",
        ),
    ];
    for (params, check) in cases {
        let ctx = context_with_client(params, vec![item(json!({}))]);
        let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
        assert_eq!(output, vec![item(json!({ "body": "ok" }))], "{check}");
    }

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 4);

    let form = &requests[0];
    assert_eq!(
        header_text(form, "content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(
        String::from_utf8(form.body.clone()).unwrap(),
        "tag=a&tag=b&name=Ana+L"
    );

    let text = &requests[1];
    assert_eq!(text.method, "PUT");
    assert_eq!(header_text(text, "content-type"), Some("text/csv"));
    assert_eq!(
        String::from_utf8(text.body.clone()).unwrap(),
        "hello, world"
    );

    let text_header = &requests[2];
    assert_eq!(
        header_text(text_header, "content-type"),
        Some("application/xml")
    );
    assert_eq!(String::from_utf8(text_header.body.clone()).unwrap(), "<a/>");

    let none = &requests[3];
    assert_eq!(none.method, "DELETE");
    assert_eq!(header_text(none, "content-type"), None);
    assert!(none.body.is_empty());
}

#[tokio::test]
async fn every_authentication_type_sets_its_header() {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&server)
        .await;

    let (basic, basic_id) = credential("basic", &[("username", "alice"), ("password", "hunter2")]);
    let (bearer, bearer_id) = credential("bearer", &[("token", "tok-123")]);
    let (header_cred, header_id) =
        credential("header", &[("name", "X-Api-Key"), ("value", "key-456")]);

    let cases = [
        (
            json!({
                "url": format!("{}/basic", server.uri()),
                "auth_type": "basic",
                "auth_basic": basic_id,
            }),
            Some((basic, "authorization", "Basic YWxpY2U6aHVudGVyMg==")),
        ),
        (
            json!({
                "url": format!("{}/bearer", server.uri()),
                "auth_type": "bearer",
                "auth_bearer": bearer_id,
            }),
            Some((bearer, "authorization", "Bearer tok-123")),
        ),
        (
            json!({
                "url": format!("{}/header", server.uri()),
                "auth_type": "header",
                "auth_header": header_id,
            }),
            Some((header_cred, "x-api-key", "key-456")),
        ),
        (
            json!({
                "url": format!("{}/none", server.uri()),
                "auth_type": "none",
            }),
            None,
        ),
    ];
    for (params, expected) in cases {
        let mut builder = FakeContext::builder(spec(params.clone())).items(vec![item(json!({}))]);
        let descriptor_node = HttpNode::new();
        builder = builder.descriptor(descriptor_node.descriptor());
        if let Some((credential, _, _)) = &expected {
            builder = builder.credential(credential.clone());
        }
        let ctx = builder.build();
        let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
        assert_eq!(output.len(), 1);
    }

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 4);
    assert_eq!(
        header_text(&requests[0], "authorization"),
        Some("Basic YWxpY2U6aHVudGVyMg==")
    );
    assert_eq!(
        header_text(&requests[1], "authorization"),
        Some("Bearer tok-123")
    );
    assert_eq!(header_text(&requests[2], "x-api-key"), Some("key-456"));
    assert_eq!(header_text(&requests[3], "authorization"), None);
}

#[tokio::test]
async fn credential_problems_are_reported_without_values() {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let url = format!("{}/", server.uri());

    // Missing credential selection.
    let params = json!({ "url": url, "auth_type": "basic" });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    assert_eq!(error.code, "invalid_params");

    // Wrong credential type.
    let (bearer, bearer_id) = credential("bearer", &[("token", "secret-token")]);
    let params = json!({ "url": url, "auth_type": "basic", "auth_basic": bearer_id });
    let ctx = FakeContext::builder(spec(params))
        .descriptor(node().descriptor())
        .items(vec![item(json!({}))])
        .credential(bearer)
        .build();
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    assert_eq!(error.code, "invalid_credential");
    assert!(!error.message.contains("secret-token"));

    // Invalid header name in a header credential.
    let (bad_header, bad_id) =
        credential("header", &[("name", "Bad Name"), ("value", "secret-value")]);
    let params = json!({ "url": url, "auth_type": "header", "auth_header": bad_id });
    let ctx = FakeContext::builder(spec(params))
        .descriptor(node().descriptor())
        .items(vec![item(json!({}))])
        .credential(bad_header)
        .build();
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    assert_eq!(error.code, "invalid_credential");
    assert!(!error.message.contains("secret-value"));
    assert!(!format!("{error:?}").contains("secret-value"));

    // Invalid header value in a header credential.
    let (bad_value, value_id) =
        credential("header", &[("name", "X-Api-Key"), ("value", "bad\nvalue")]);
    let params = json!({ "url": url, "auth_type": "header", "auth_header": value_id });
    let ctx = FakeContext::builder(spec(params))
        .descriptor(node().descriptor())
        .items(vec![item(json!({}))])
        .credential(bad_value)
        .build();
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    assert_eq!(error.code, "invalid_credential");
    assert!(!error.message.contains("bad\nvalue"));

    assert!(
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty()
    );
}

#[tokio::test]
async fn responses_parse_as_automatic_json_or_text_with_optional_metadata() {
    let server = MockServer::start().await;
    Mock::given(path("/json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
        .mount(&server)
        .await;
    Mock::given(path("/problem"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw("{\"title\":\"x\"}", "application/problem+json"),
        )
        .mount(&server)
        .await;
    Mock::given(path("/plain-json"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("{\"a\":1}", "text/plain"))
        .mount(&server)
        .await;
    Mock::given(path("/no-type"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw("{\"a\":1}", "application/octet-stream"),
        )
        .mount(&server)
        .await;
    Mock::given(path("/created"))
        .respond_with(
            ResponseTemplate::new(201)
                .insert_header("X-Custom", "yes")
                .set_body_string("created"),
        )
        .mount(&server)
        .await;
    Mock::given(path("/broken"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("{not json", "application/json"))
        .mount(&server)
        .await;

    // Automatic JSON by content type.
    let params = json!({ "url": format!("{}/json", server.uri()) });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": { "ok": true } }))]);

    // Automatic JSON with a +json type.
    let params = json!({ "url": format!("{}/problem", server.uri()) });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": { "title": "x" } }))]);

    // Automatic text when the content type is not JSON.
    let params = json!({ "url": format!("{}/plain-json", server.uri()) });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": "{\"a\":1}" }))]);

    // Forced JSON ignores the content type.
    let params = json!({ "url": format!("{}/no-type", server.uri()), "response_type": "json" });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": { "a": 1 } }))]);

    // Forced text keeps JSON text.
    let params = json!({ "url": format!("{}/json", server.uri()), "response_type": "text" });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    let body = output[0].json.get("body").unwrap();
    assert_eq!(body.as_str().unwrap(), "{\"ok\":true}");

    // Metadata is added only when asked.
    let params = json!({ "url": format!("{}/created", server.uri()) });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output[0].json.len(), 1);
    let params = json!({
        "url": format!("{}/created", server.uri()),
        "include_status": true,
        "include_headers": true,
    });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    let json = &output[0].json;
    assert_eq!(json.get("body").unwrap(), &json!("created"));
    assert_eq!(json.get("status").unwrap(), &json!(201));
    let headers = json.get("headers").unwrap().as_object().unwrap();
    assert_eq!(headers.get("x-custom").unwrap(), &json!("yes"));
    assert!(
        headers
            .get("content-type")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("text/plain")
    );

    // Invalid JSON in JSON mode or with a JSON content type is an error.
    for params in [
        json!({ "url": format!("{}/broken", server.uri()) }),
        json!({ "url": format!("{}/broken", server.uri()), "response_type": "json" }),
    ] {
        let ctx = context_with_client(params, vec![item(json!({}))]);
        let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
        assert_eq!(error.code, "invalid_response");
        assert!(!error.retryable);
        assert!(
            error.message.contains("did not return valid JSON"),
            "{}",
            error.message
        );
    }
    let params = json!({ "url": format!("{}/broken", server.uri()), "response_type": "text" });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output[0].json.get("body").unwrap(), &json!("{not json"));
}

#[tokio::test]
async fn bodyless_responses_are_not_parsed_as_json() {
    let server = MockServer::start().await;
    Mock::given(match_method("HEAD"))
        .and(path("/head"))
        .respond_with(ResponseTemplate::new(200).insert_header("Content-Type", "application/json"))
        .mount(&server)
        .await;
    Mock::given(path("/no-content"))
        .respond_with(ResponseTemplate::new(204).insert_header("Content-Type", "application/json"))
        .mount(&server)
        .await;
    Mock::given(path("/reset"))
        .respond_with(ResponseTemplate::new(205).insert_header("Content-Type", "application/json"))
        .mount(&server)
        .await;
    Mock::given(path("/not-modified"))
        .respond_with(ResponseTemplate::new(304).insert_header("Content-Type", "application/json"))
        .mount(&server)
        .await;

    for response_type in [None, Some("json"), Some("text")] {
        let expected = if response_type == Some("json") {
            json!(null)
        } else {
            json!("")
        };
        let mut params = json!({
            "method": "HEAD",
            "url": format!("{}/head", server.uri()),
            "include_status": true,
        });
        if let Some(kind) = response_type {
            params["response_type"] = json!(kind);
        }
        let ctx = context_with_client(params, vec![item(json!({}))]);
        let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
        assert_eq!(output[0].json["status"], 200);
        assert_eq!(output[0].json["body"], expected, "{response_type:?} HEAD");

        for path_suffix in ["no-content", "reset", "not-modified"] {
            let mut params = json!({
                "method": "DELETE",
                "url": format!("{}/{path_suffix}", server.uri()),
                "include_status": true,
            });
            if let Some(kind) = response_type {
                params["response_type"] = json!(kind);
            }
            let ctx = context_with_client(params, vec![item(json!({}))]);
            let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
            assert_eq!(
                output[0].json["body"], expected,
                "{response_type:?} {path_suffix}"
            );
        }
    }
}

#[tokio::test]
async fn statuses_mark_retry_classes_and_respect_retry_after() {
    let server = MockServer::start().await;
    let future = (chrono::Utc::now() + chrono::Duration::seconds(120)).to_rfc2822();
    let statuses = [
        ("408", 408, None),
        ("425", 425, None),
        ("429", 429, Some("2")),
        ("500", 500, None),
        ("503", 503, Some("120")),
        ("502", 502, None),
        ("400", 400, None),
        ("404", 404, None),
    ];
    for (name, status, retry_after) in &statuses {
        let mut response = ResponseTemplate::new(*status);
        if let Some(value) = retry_after {
            response = response.insert_header("Retry-After", *value);
        }
        if *name == "502" {
            response = response.insert_header("Retry-After", future.clone());
        }
        if *name == "400" {
            response = response.insert_header("Retry-After", "not a delay");
        }
        Mock::given(path(format!("/{name}")))
            .respond_with(response)
            .mount(&server)
            .await;
    }

    let (bearer, bearer_id) = credential("bearer", &[("token", "super-secret-token")]);
    for (name, status, retry_after) in &statuses {
        let params = json!({
            "url": format!("{}/{name}", server.uri()),
            "auth_type": "bearer",
            "auth_bearer": bearer_id,
        });
        let ctx = FakeContext::builder(spec(params))
            .descriptor(node().descriptor())
            .items(vec![item(json!({}))])
            .credential(bearer.clone())
            .build();
        let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
        assert_eq!(error.code, "http_status", "{name}");
        assert_eq!(
            error.details.as_ref().unwrap()["status"],
            json!(status),
            "{name}"
        );
        assert!(
            error.message.contains(&status.to_string()),
            "{name}: {}",
            error.message
        );
        let expect_retryable = matches!(status, 408 | 425 | 429 | 500..=599);
        assert_eq!(error.retryable, expect_retryable, "{name}");
        let expected_wait = match *retry_after {
            Some("120") => Some(Duration::from_secs(60)),
            Some("2") => Some(Duration::from_secs(2)),
            _ if *name == "502" => Some(Duration::from_secs(60)),
            _ => None,
        };
        assert_eq!(error.retry_after, expected_wait, "{name}");
        // Errors never include credentials or request headers.
        let rendered = format!("{error:?} {}", error.message);
        let serialized = serde_json::to_string(&error).unwrap();
        for text in [rendered, serialized] {
            assert!(!text.contains("super-secret-token"), "{name}: {text}");
            assert!(!text.contains("authorization"), "{name}: {text}");
        }
        assert!(ctx.logs().is_empty(), "{name}");
    }

    // A past HTTP-date means no wait.
    let server2 = MockServer::start().await;
    Mock::given(path("/old"))
        .respond_with(
            ResponseTemplate::new(503)
                .insert_header("Retry-After", "Wed, 21 Oct 2015 07:28:00 GMT"),
        )
        .mount(&server2)
        .await;
    let params = json!({ "url": format!("{}/old", server2.uri()) });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    assert!(error.retryable);
    assert_eq!(error.retry_after, None);
}

#[tokio::test]
async fn timeout_and_response_size_limits_fail_with_clear_errors() {
    let server = MockServer::start().await;
    Mock::given(path("/slow"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(300)))
        .mount(&server)
        .await;
    Mock::given(path("/size"))
        .respond_with(ResponseTemplate::new(200).set_body_string("0123456789"))
        .mount(&server)
        .await;

    let params = json!({
        "url": format!("{}/slow", server.uri()),
        "timeout_ms": 40,
    });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    assert_eq!(error.code, "http_timeout");
    assert!(error.retryable);

    let params = json!({
        "url": format!("{}/size", server.uri()),
        "max_response_bytes": 5,
    });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    assert_eq!(error.code, "response_too_large");
    assert!(!error.retryable);
    assert!(error.message.contains("5"), "{}", error.message);

    // Exactly at the limit is allowed.
    let params = json!({
        "url": format!("{}/size", server.uri()),
        "max_response_bytes": 10,
    });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": "0123456789" }))]);
}

#[tokio::test]
async fn connection_failures_are_retryable() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let (bearer, bearer_id) = credential("bearer", &[("token", "hidden-token")]);
    let params = json!({
        "url": format!("http://127.0.0.1:{port}/"),
        "auth_type": "bearer",
        "auth_bearer": bearer_id,
    });
    let ctx = FakeContext::builder(spec(params))
        .descriptor(node().descriptor())
        .items(vec![item(json!({}))])
        .credential(bearer)
        .build();
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    assert_eq!(error.code, "http_connection");
    assert!(error.retryable);
    assert!(
        error.message.contains("could not be reached"),
        "{}",
        error.message
    );
    assert!(!format!("{error:?}").contains("hidden-token"));
}

// ---------------------------------------------------------------------------
// Redirects and credentials
// ---------------------------------------------------------------------------

#[tokio::test]
async fn redirects_follow_method_body_and_limit_rules() {
    let server = MockServer::start().await;
    Mock::given(path("/start"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/final"))
        .mount(&server)
        .await;
    Mock::given(path("/final"))
        .respond_with(ResponseTemplate::new(200).set_body_string("done"))
        .mount(&server)
        .await;
    Mock::given(path("/dir/a"))
        .respond_with(ResponseTemplate::new(301).insert_header("Location", "final"))
        .mount(&server)
        .await;
    Mock::given(path("/dir/final"))
        .respond_with(ResponseTemplate::new(200).set_body_string("relative"))
        .mount(&server)
        .await;
    Mock::given(path("/submit303"))
        .respond_with(ResponseTemplate::new(303).insert_header("Location", "/done303"))
        .mount(&server)
        .await;
    Mock::given(path("/done303"))
        .respond_with(ResponseTemplate::new(200).set_body_string("gone"))
        .mount(&server)
        .await;
    Mock::given(path("/submit307"))
        .respond_with(ResponseTemplate::new(307).insert_header("Location", "/done307"))
        .mount(&server)
        .await;
    Mock::given(path("/done307"))
        .respond_with(ResponseTemplate::new(200).set_body_string("kept"))
        .mount(&server)
        .await;
    Mock::given(path("/loop"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/loop"))
        .mount(&server)
        .await;
    Mock::given(path("/bad-scheme"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "ftp://example.com/x"))
        .mount(&server)
        .await;
    Mock::given(path("/bad-creds"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("Location", "http://user:hunter2@127.0.0.1/x"),
        )
        .mount(&server)
        .await;

    // Follows a relative redirect.
    let params = json!({ "url": format!("{}/start", server.uri()) });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": "done" }))]);

    let params = json!({ "url": format!("{}/dir/a", server.uri()) });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": "relative" }))]);

    // 303 turns POST into GET and drops the body and payload headers.
    let params = json!({
        "method": "POST",
        "url": format!("{}/submit303", server.uri()),
        "body_type": "json",
        "body_json": { "a": 1 },
        "headers": [{ "name": "Content-Language", "value": "en" }],
    });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": "gone" }))]);

    // 307 keeps the method, body, and content type.
    let params = json!({
        "method": "POST",
        "url": format!("{}/submit307", server.uri()),
        "body_type": "json",
        "body_json": { "a": 1 },
    });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": "kept" }))]);

    let requests = server.received_requests().await.unwrap();
    let done303 = requests
        .iter()
        .find(|request| request.url.path() == "/done303")
        .unwrap();
    assert_eq!(done303.method, "GET");
    assert!(done303.body.is_empty());
    assert_eq!(header_text(done303, "content-type"), None);
    assert_eq!(header_text(done303, "content-language"), Some("en"));

    let done307 = requests
        .iter()
        .find(|request| request.url.path() == "/done307")
        .unwrap();
    assert_eq!(done307.method, "POST");
    assert_eq!(
        serde_json::from_slice::<Value>(&done307.body).unwrap(),
        json!({ "a": 1 })
    );
    assert_eq!(
        header_text(done307, "content-type"),
        Some("application/json")
    );

    // Not following returns the redirect response itself.
    let params = json!({
        "url": format!("{}/start", server.uri()),
        "redirect": "none",
        "include_status": true,
    });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output[0].json["status"], 302);
    assert_eq!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == "/final")
            .count(),
        1,
        "redirect none must not request /final a second time"
    );

    // Too many redirects.
    let params = json!({
        "url": format!("{}/loop", server.uri()),
        "max_redirects": 2,
    });
    let ctx = context_with_client(params, vec![item(json!({}))]);
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    assert_eq!(error.code, "too_many_redirects");
    assert!(!error.retryable);
    let looped = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/loop")
        .count();
    assert_eq!(looped, 3);

    // Invalid redirect targets fail without following them.
    for path in ["/bad-scheme", "/bad-creds"] {
        let params = json!({ "url": format!("{}{path}", server.uri()) });
        let ctx = context_with_client(params, vec![item(json!({}))]);
        let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
        assert_eq!(error.code, "invalid_redirect", "{path}");
        assert!(!error.retryable);
        assert!(!format!("{error:?}").contains("hunter2"), "{path}");
    }
}

#[tokio::test]
async fn cross_origin_redirects_drop_credentials_but_keep_other_headers() {
    let first = MockServer::start().await;
    let second = MockServer::start().await;
    let second_url = format!("{}/target", second.uri());
    Mock::given(path("/start"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", second_url.as_str()))
        .mount(&first)
        .await;
    Mock::given(path("/target"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&second)
        .await;
    Mock::given(path("/same"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/same-final"))
        .mount(&first)
        .await;
    Mock::given(path("/same-final"))
        .respond_with(ResponseTemplate::new(200).set_body_string("same"))
        .mount(&first)
        .await;
    Mock::given(path("/target"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&first)
        .await;
    Mock::given(path("/host"))
        .respond_with(ResponseTemplate::new(302).insert_header(
            "Location",
            format!("http://localhost:{}/target", first.address().port()),
        ))
        .mount(&first)
        .await;

    let (bearer, bearer_id) = credential("bearer", &[("token", "secret-bearer")]);
    let params = json!({
        "url": format!("{}/start", first.uri()),
        "auth_type": "bearer",
        "auth_bearer": bearer_id,
        "headers": [
            { "name": "Cookie", "value": "session=secret-cookie" },
            { "name": "X-Trace", "value": "keep-me" },
        ],
    });
    let ctx = OverrideContext::new(
        FakeContext::builder(spec(params))
            .descriptor(node().descriptor())
            .items(vec![item(json!({}))])
            .credential(bearer.clone())
            .build(),
    )
    .with_client(build_client(false).unwrap());
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": "ok" }))]);

    let first_requests = first.received_requests().await.unwrap();
    let start = first_requests
        .iter()
        .find(|request| request.url.path() == "/start")
        .unwrap();
    assert_eq!(
        header_text(start, "authorization"),
        Some("Bearer secret-bearer")
    );
    assert_eq!(header_text(start, "cookie"), Some("session=secret-cookie"));
    let target = second.received_requests().await.unwrap();
    let target = &target[0];
    assert_eq!(header_text(target, "authorization"), None);
    assert_eq!(header_text(target, "cookie"), None);
    assert_eq!(header_text(target, "x-trace"), Some("keep-me"));

    // A different port is a different origin, even on the same host.
    let (custom, custom_id) =
        credential("header", &[("name", "X-Api-Key"), ("value", "secret-key")]);
    let params = json!({
        "url": format!("{}/start", first.uri()),
        "auth_type": "header",
        "auth_header": custom_id,
        "headers": [{ "name": "Authorization", "value": "Bearer manual-secret" }],
    });
    let ctx = OverrideContext::new(
        FakeContext::builder(spec(params))
            .descriptor(node().descriptor())
            .items(vec![item(json!({}))])
            .credential(custom)
            .build(),
    )
    .with_client(build_client(false).unwrap());
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output.len(), 1);
    let target = second.received_requests().await.unwrap();
    let target = &target[1];
    assert_eq!(header_text(target, "x-api-key"), None);
    assert_eq!(header_text(target, "authorization"), None);
    let first_requests = first.received_requests().await.unwrap();
    let start = first_requests
        .iter()
        .rev()
        .find(|request| request.url.path() == "/start")
        .unwrap();
    assert_eq!(header_text(start, "x-api-key"), Some("secret-key"));

    // Same-origin redirect keeps credentials on every hop.
    let params = json!({
        "url": format!("{}/same", first.uri()),
        "auth_type": "bearer",
        "auth_bearer": bearer_id,
    });
    let ctx = OverrideContext::new(
        FakeContext::builder(spec(params))
            .descriptor(node().descriptor())
            .items(vec![item(json!({}))])
            .credential(bearer.clone())
            .build(),
    )
    .with_client(build_client(false).unwrap());
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": "same" }))]);
    let first_requests = first.received_requests().await.unwrap();
    let same = first_requests
        .iter()
        .find(|request| request.url.path() == "/same")
        .unwrap();
    let same_final = first_requests
        .iter()
        .find(|request| request.url.path() == "/same-final")
        .unwrap();
    assert_eq!(
        header_text(same, "authorization"),
        Some("Bearer secret-bearer")
    );
    assert_eq!(
        header_text(same_final, "authorization"),
        Some("Bearer secret-bearer")
    );

    // A host name change is an origin change even when it reaches the same server.
    let params = json!({
        "url": format!("{}/host", first.uri()),
        "auth_type": "bearer",
        "auth_bearer": bearer_id,
    });
    let ctx = OverrideContext::new(
        FakeContext::builder(spec(params))
            .descriptor(node().descriptor())
            .items(vec![item(json!({}))])
            .credential(bearer.clone())
            .build(),
    )
    .with_client(build_client(false).unwrap());
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": "ok" }))]);
    let first_requests = first.received_requests().await.unwrap();
    let host_hop = first_requests
        .iter()
        .rev()
        .find(|request| request.url.path() == "/target")
        .unwrap();
    assert_eq!(header_text(host_hop, "authorization"), None);
}

#[tokio::test]
async fn credentials_are_not_resent_when_a_redirect_chain_returns_to_the_first_origin() {
    let first = MockServer::start().await;
    let second = MockServer::start().await;
    let final_url = format!("{}/final", first.uri());
    let second_url = format!("{}/hop", second.uri());
    Mock::given(path("/start"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", second_url.as_str()))
        .mount(&first)
        .await;
    Mock::given(path("/hop"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", final_url.as_str()))
        .mount(&second)
        .await;
    Mock::given(path("/final"))
        .respond_with(ResponseTemplate::new(200).set_body_string("back"))
        .mount(&first)
        .await;

    let (bearer, bearer_id) = credential("bearer", &[("token", "secret-bearer")]);
    let params = json!({
        "url": format!("{}/start", first.uri()),
        "auth_type": "bearer",
        "auth_bearer": bearer_id,
    });
    let ctx = OverrideContext::new(
        FakeContext::builder(spec(params))
            .descriptor(node().descriptor())
            .items(vec![item(json!({}))])
            .credential(bearer)
            .build(),
    )
    .with_client(build_client(false).unwrap());
    let output = run_with(&ctx, vec![item(json!({}))]).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": "back" }))]);

    let first_requests = first.received_requests().await.unwrap();
    let start = first_requests
        .iter()
        .find(|request| request.url.path() == "/start")
        .unwrap();
    assert_eq!(
        header_text(start, "authorization"),
        Some("Bearer secret-bearer")
    );
    let returned = first_requests
        .iter()
        .find(|request| request.url.path() == "/final")
        .unwrap();
    assert_eq!(header_text(returned, "authorization"), None);
    let second_requests = second.received_requests().await.unwrap();
    assert_eq!(header_text(&second_requests[0], "authorization"), None);
}

// ---------------------------------------------------------------------------
// Per-item execution
// ---------------------------------------------------------------------------

struct BarrierResponder {
    target: usize,
    barrier: Arc<(Mutex<BarrierState>, Condvar)>,
}

struct BarrierState {
    arrived: usize,
    max: usize,
}

impl Respond for BarrierResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let (lock, wake) = &*self.barrier;
        {
            let mut state = lock.lock().unwrap();
            state.arrived += 1;
            state.max = state.max.max(state.arrived);
            wake.notify_all();
            let deadline = Instant::now() + Duration::from_secs(2);
            while state.arrived < self.target && Instant::now() < deadline {
                let (next, _) = wake.wait_timeout(state, Duration::from_millis(20)).unwrap();
                state = next;
            }
        }
        let id = request
            .url
            .path()
            .rsplit('/')
            .next()
            .and_then(|part| part.parse::<u64>().ok())
            .unwrap_or(0);
        let delay = match id {
            0 => 150,
            1 => 0,
            _ => 60,
        };
        ResponseTemplate::new(200)
            .set_body_json(json!({ "id": id }))
            .set_delay(Duration::from_millis(delay))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn per_item_requests_run_concurrently_and_keep_item_order() {
    let server = MockServer::start().await;
    let barrier = Arc::new((
        Mutex::new(BarrierState { arrived: 0, max: 0 }),
        Condvar::new(),
    ));
    Mock::given(wiremock::matchers::any())
        .respond_with(BarrierResponder {
            target: 3,
            barrier: Arc::clone(&barrier),
        })
        .mount(&server)
        .await;
    let items = vec![
        item(json!({ "id": 0 })),
        item(json!({ "id": 1 })),
        item(json!({ "id": 2 })),
    ];
    let params = json!({
        "url": format!("{}/items/{{{{ $json.id }}}}", server.uri()),
        "mode": "each",
        "concurrency": 3,
    });
    let ctx = context_with_client(params, items.clone());
    let output = run_with(&ctx, items).await.unwrap();
    assert_eq!(
        output,
        vec![
            item(json!({ "body": { "id": 0 } })),
            item(json!({ "body": { "id": 1 } })),
            item(json!({ "body": { "id": 2 } })),
        ]
    );
    let state = barrier.0.lock().unwrap();
    assert_eq!(
        state.max, 3,
        "all three requests should be in flight at once"
    );
}

#[tokio::test]
async fn per_item_concurrency_one_runs_in_order_without_overlap() {
    let server = MockServer::start().await;
    let barrier = Arc::new((
        Mutex::new(BarrierState { arrived: 0, max: 0 }),
        Condvar::new(),
    ));
    Mock::given(wiremock::matchers::any())
        .respond_with(BarrierResponder {
            target: 1,
            barrier: Arc::clone(&barrier),
        })
        .mount(&server)
        .await;
    let items = vec![item(json!({ "id": 0 })), item(json!({ "id": 1 }))];
    let params = json!({
        "url": format!("{}/items/{{{{ $json.id }}}}", server.uri()),
        "mode": "each",
        "concurrency": 1,
    });
    let ctx = context_with_client(params, items.clone());
    let output = run_with(&ctx, items).await.unwrap();
    assert_eq!(
        output,
        vec![
            item(json!({ "body": { "id": 0 } })),
            item(json!({ "body": { "id": 1 } })),
        ]
    );
    let requests = server.received_requests().await.unwrap();
    let paths: Vec<&str> = requests.iter().map(|request| request.url.path()).collect();
    assert_eq!(paths, vec!["/items/0", "/items/1"]);
}

#[tokio::test]
async fn per_item_requests_resolve_expressions_for_each_item() {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(|request: &Request| {
            let id: u64 = request
                .url
                .path()
                .rsplit('/')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            ResponseTemplate::new(200).set_body_json(json!({ "id": id }))
        })
        .mount(&server)
        .await;
    let items = vec![
        item(json!({ "id": 1, "name": "one" })),
        item(json!({ "id": 2, "name": "two" })),
    ];
    let params = json!({
        "method": "POST",
        "url": format!("{}/items/{{{{ $json.id }}}}", server.uri()),
        "headers": [{ "name": "X-Item", "value": "{{ $json.name }}" }],
        "body_type": "json",
        "body_json": "{{ $json.id }}",
        "mode": "each",
    });
    let ctx = context_with_client(params, items.clone());
    let output = run_with(&ctx, items).await.unwrap();
    assert_eq!(
        output,
        vec![
            item(json!({ "body": { "id": 1 } })),
            item(json!({ "body": { "id": 2 } })),
        ]
    );
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(header_text(&requests[0], "x-item"), Some("one"));
    assert_eq!(header_text(&requests[1], "x-item"), Some("two"));
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[0].body).unwrap(),
        json!(1)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[1].body).unwrap(),
        json!(2)
    );
}

#[tokio::test]
async fn once_mode_sends_a_single_request_and_empty_input_sends_none() {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(200).set_body_string("once"))
        .mount(&server)
        .await;
    let items = vec![item(json!({ "id": 1 })), item(json!({ "id": 2 }))];
    let params = json!({ "url": format!("{}/once", server.uri()) });
    let ctx = context_with_client(params, items.clone());
    let output = run_with(&ctx, items).await.unwrap();
    assert_eq!(output, vec![item(json!({ "body": "once" }))]);

    let params = json!({ "url": format!("{}/empty", server.uri()), "mode": "each" });
    let ctx = context_with_client(params, Vec::new());
    let output = run_with(&ctx, Vec::new()).await.unwrap();
    assert!(output.is_empty());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

// ---------------------------------------------------------------------------
// Cancellation and invalid input
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cancellation_stops_a_request_without_retrying() {
    let server = MockServer::start().await;
    Mock::given(path("/slow"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(500)))
        .mount(&server)
        .await;

    // Already cancelled: no request is sent.
    let token = CancellationToken::new();
    token.cancel();
    let params = json!({ "url": format!("{}/slow", server.uri()) });
    let ctx =
        OverrideContext::new(context(params.clone(), vec![item(json!({}))])).with_cancel(token);
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    assert_eq!(error.code, "cancelled");
    assert!(!error.retryable);
    assert!(
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty()
    );

    // Cancelled while waiting.
    let token = CancellationToken::new();
    let ctx =
        OverrideContext::new(context(params, vec![item(json!({}))])).with_cancel(token.clone());
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        token.cancel();
    });
    let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
    canceller.await.unwrap();
    assert_eq!(error.code, "cancelled");
    assert!(!error.retryable);
}

#[tokio::test]
async fn invalid_runtime_parameters_are_reported_before_sending() {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    let cases = [
        (json!({ "url": "ftp://example.com/" }), "invalid_params"),
        (
            json!({ "url": format!("{}/", server.uri()), "method": "TRACE" }),
            "invalid_params",
        ),
        (
            json!({
                "url": format!("{}/", server.uri()),
                "headers": [{ "name": "Bad Name", "value": "x" }],
            }),
            "invalid_params",
        ),
        (
            json!({
                "url": format!("{}/", server.uri()),
                "headers": [{ "name": "X-Test", "value": "bad\nvalue" }],
            }),
            "invalid_params",
        ),
        (
            json!({
                "url": format!("{}/", server.uri()),
                "body_type": "text",
                "content_type": "bad\nvalue",
            }),
            "invalid_params",
        ),
        (
            json!({
                "url": format!("{}/", server.uri()),
                "mode": "each",
                "concurrency": 99,
            }),
            "invalid_params",
        ),
        (
            json!({
                "url": format!("{}/", server.uri()),
                "max_redirects": 99,
            }),
            "invalid_params",
        ),
    ];
    for (params, code) in cases {
        let ctx = context_with_client(params, vec![item(json!({}))]);
        let error = run_with(&ctx, vec![item(json!({}))]).await.unwrap_err();
        assert_eq!(error.code, code);
        assert!(!error.retryable);
    }
    assert!(
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .is_empty()
    );
}
