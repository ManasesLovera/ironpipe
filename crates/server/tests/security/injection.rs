//! Injection tests: SQL, HTML/script tags, HTTP headers, and script sandbox
//! access, all through real requests.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::support::{
    TestApp, edge, edge_port, extract_resume_link, node, resume_path, set_params, workflow,
};

fn approval_workflow(message: &str, details: &str, extra: Value) -> Value {
    let mut params = json!({
        "message": message,
        "details": details,
        "allow_comment": true,
        "approve_label": "Approve",
        "reject_label": "Reject",
    });
    if let (Some(base), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    workflow(
        "Approval",
        vec![
            node("start", "trigger.manual", json!({})),
            node("approve", "logic.approval", params),
            node("done", "logic.set", set_params("branch", json!("done"))),
        ],
        vec![
            edge_port("start", "main", "approve", "main"),
            edge_port("approve", "approved", "done", "main"),
            edge_port("approve", "rejected", "done", "main"),
            edge_port("approve", "timeout", "done", "main"),
        ],
    )
}

#[tokio::test]
async fn sql_injection_in_search_and_filters_is_data_not_sql() {
    let app = TestApp::sqlite().await;
    let cookie = app.setup().await;
    app.create_workflow(&cookie, workflow("Alpha", vec![], vec![]))
        .await;
    let beta = app
        .create_workflow(&cookie, workflow("Beta", vec![], vec![]))
        .await;
    app.create_workflow(&cookie, workflow("100%_literal", vec![], vec![]))
        .await;

    for payload in [
        "%' OR 1=1 --",
        "'; DROP TABLE workflows; --",
        "\" OR \"1\"=\"1",
        "%' UNION SELECT * FROM owner --",
    ] {
        let encoded: String = url::form_urlencoded::byte_serialize(payload.as_bytes()).collect();
        let response = app
            .call(Method::GET, &format!("/api/workflows?search={encoded}"))
            .cookie(&cookie)
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::OK,
            "{payload}: {}",
            response.text
        );
        assert_eq!(
            response.json["total"],
            json!(0),
            "{payload}: {}",
            response.text
        );
        assert_eq!(response.json["workflows"].as_array().unwrap().len(), 0);
    }

    // `%` and `_` in a search are literal, not wildcards.
    let encoded: String = url::form_urlencoded::byte_serialize(b"100%_").collect();
    let literal = app
        .call(Method::GET, &format!("/api/workflows?search={encoded}"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(literal.status, StatusCode::OK, "{}", literal.text);
    assert_eq!(literal.json["total"], json!(1), "{}", literal.text);
    assert_eq!(literal.json["workflows"][0]["name"], json!("100%_literal"));

    // The table is intact: a normal search still finds Beta.
    let beta_search = app
        .call(Method::GET, "/api/workflows?search=Beta")
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(beta_search.json["total"], json!(1));
    assert_eq!(
        beta_search.json["workflows"][0]["id"].as_str().unwrap(),
        beta
    );
}

#[tokio::test]
async fn sql_injection_filters_return_validation_errors_not_database_errors() {
    let app = TestApp::sqlite().await;
    let cookie = app.setup().await;
    for (method, path) in [
        (Method::GET, "/api/workflows?limit=1%20OR%201=1"),
        (Method::GET, "/api/runs?status=running'%20OR%20'1'='1"),
        (Method::GET, "/api/runs?workflow_id=not-a-uuid"),
    ] {
        let response = app.call(method, path).cookie(&cookie).send().await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(response.error_code(), "malformed_request", "{path}");
    }
}

#[tokio::test]
async fn public_pages_escape_untrusted_text_and_set_a_strict_csp() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let payload = r#"" ><script>alert('xss')</script><img src=x onerror=alert(1)>"#;

    // Form page: every owner-controlled string is escaped and the CSP forbids scripts.
    let form_params = json!({
        "path": "escape-form",
        "title": format!("Title {payload}"),
        "description": format!("Description {payload}"),
        "fields": [{
            "key": format!("key{payload}"),
            "label": format!("Label {payload}"),
            "type": "text",
            "required": false,
            "placeholder": format!("Placeholder {payload}"),
            "options": [],
        }],
        "ending": "message",
        "ending_message": format!("Thanks {payload}"),
        "ending_url": "",
        "submit_label": format!("Send {payload}"),
    });
    app.create_workflow_and_publish(
        &cookie,
        workflow(
            &format!("Form {payload}"),
            vec![node("form", "trigger.form", form_params)],
            vec![],
        ),
    )
    .await;
    let form = app.get("/form/escape-form").await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(!form.text.contains(payload), "{}", form.text);
    assert!(
        form.text
            .contains("&lt;script&gt;alert(&#39;xss&#39;)&lt;/script&gt;")
    );
    let form_csp = form.header("content-security-policy").unwrap();
    assert!(form_csp.contains("default-src 'none'"), "{form_csp}");
    assert!(!form_csp.contains("script-src"), "{form_csp}");
    assert_eq!(form.header("x-content-type-options"), Some("nosniff"));

    // Approval resume page: message, details, and button labels are escaped, and
    // the page is not framed or cached.
    let id = app
        .create_workflow(&cookie, approval_workflow(payload, payload, json!({})))
        .await;
    let run = app.run_draft(&cookie, &id, json!({})).await;
    let detail = app.wait_status(&cookie, run, "waiting").await;
    let path = resume_path(&app, &extract_resume_link(&detail).unwrap());
    let approval = app.get(&path).await;
    assert_eq!(approval.status, StatusCode::OK);
    assert!(!approval.text.contains(payload), "{}", approval.text);
    assert!(approval.text.contains("&lt;script&gt;"));
    assert_eq!(approval.header("referrer-policy"), Some("same-origin"));
    let approval_csp = approval.header("content-security-policy").unwrap();
    assert!(
        approval_csp.contains("frame-ancestors 'none'"),
        "{approval_csp}"
    );
    assert!(!approval_csp.contains("script-src"), "{approval_csp}");

    // Chat page: the welcome message is escaped, and scripts load only from self.
    let chat_params = json!({
        "path": "escape-chat",
        "welcome_message": format!("Welcome {payload}"),
        "access": "public",
        "password_credential": "",
        "allowed_origins": "",
    });
    app.create_workflow_and_publish(
        &cookie,
        workflow(
            "Chat <b>title</b>",
            vec![node("chat", "trigger.chat", chat_params)],
            vec![],
        ),
    )
    .await;
    let chat = app.get("/chat/escape-chat").await;
    assert_eq!(chat.status, StatusCode::OK);
    assert!(!chat.text.contains(payload), "{}", chat.text);
    assert!(!chat.text.contains("Welcome <"), "{}", chat.text);
    let chat_csp = chat.header("content-security-policy").unwrap();
    assert!(chat_csp.contains("script-src 'self'"), "{chat_csp}");
    assert!(!chat_csp.contains("unsafe-eval"), "{chat_csp}");
}

#[tokio::test]
async fn webhook_response_headers_cannot_set_cookies_or_inject_headers() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;

    let respond = |path: &str, headers: Value| {
        workflow(
            "Respond",
            vec![
                node(
                    "hook",
                    "trigger.webhook",
                    json!({
                        "path": path,
                        "method": "POST",
                        "authentication": "none",
                        "response_mode": "respond_step",
                    }),
                ),
                node(
                    "respond",
                    "action.respond",
                    json!({
                        "status": 200,
                        "headers": headers,
                        "body_type": "text",
                        "body_text": "ok",
                    }),
                ),
            ],
            vec![edge("hook", "respond")],
        )
    };

    app.create_workflow_and_publish(
        &cookie,
        respond(
            "headers-blocked",
            json!([
                { "name": "set-cookie", "value": "evil=1" },
                { "name": "x-ok", "value": "1" },
            ]),
        ),
    )
    .await;
    let blocked = app
        .call(Method::POST, "/hook/headers-blocked")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(blocked.status, StatusCode::OK, "{}", blocked.text);
    assert_eq!(blocked.header("x-ok"), Some("1"));
    assert!(blocked.headers.get("set-cookie").is_none());

    app.create_workflow_and_publish(
        &cookie,
        respond(
            "headers-crlf",
            json!([{ "name": "x-echo", "value": "{{ $json.body.value }}" }]),
        ),
    )
    .await;
    let injected = app
        .call(Method::POST, "/hook/headers-crlf")
        .json(json!({ "value": "ok\r\nx-injected: yes" }))
        .send()
        .await;
    assert!(
        injected.headers.get("x-injected").is_none(),
        "{:?}",
        injected.headers
    );
    assert_ne!(injected.status, StatusCode::OK);
    assert!(injected.headers.get("set-cookie").is_none());

    // Unknown webhook bodies and import errors use the shared error envelope and
    // never echo raw input back.
    app.create_workflow_and_publish(
        &cookie,
        workflow(
            "Webhook",
            vec![node(
                "hook",
                "trigger.webhook",
                json!({
                    "path": "bad-body",
                    "method": "POST",
                    "authentication": "none",
                    "response_mode": "immediate",
                }),
            )],
            vec![],
        ),
    )
    .await;
    let bad_json = r#"{"marker":"<script>alert(1)</script>""#;
    let bad = app
        .call(Method::POST, "/hook/bad-body")
        .raw_body(bad_json.as_bytes(), "application/json")
        .send()
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad.error_code(), "malformed_request");
    assert!(!bad.text.contains("<script>"));
}

#[tokio::test]
async fn workflow_import_rejects_unknown_fields_and_keeps_the_error_shape() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;
    let mut draft = workflow("Imported", vec![], vec![]);
    draft
        .as_object_mut()
        .unwrap()
        .insert("evil".to_owned(), json!("<script>"));
    let rejected = app
        .call(Method::POST, "/api/workflows/import")
        .session(&cookie)
        .json(draft.clone())
        .send()
        .await;
    assert_eq!(rejected.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(rejected.error_code(), "validation_failed");
    assert!(!rejected.text.contains("<script>"));
    assert!(rejected.json["error"]["issues"].is_array());

    let mut node_field = draft.clone();
    node_field.as_object_mut().unwrap().remove("evil");
    node_field["nodes"] = json!([{
        "id": "a",
        "type": "trigger.manual",
        "type_version": 1,
        "name": "A",
        "params": {},
        "unexpected": true,
    }]);
    let rejected = app
        .call(Method::POST, "/api/workflows/import")
        .session(&cookie)
        .json(node_field)
        .send()
        .await;
    assert_eq!(rejected.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(rejected.error_code(), "validation_failed");
    assert!(rejected.text.contains("unexpected"), "{}", rejected.text);

    let malformed = app
        .call(Method::POST, "/api/workflows/import")
        .session(&cookie)
        .raw_body(b"{not json", "application/json")
        .send()
        .await;
    assert_eq!(malformed.status, StatusCode::BAD_REQUEST);
    assert_eq!(malformed.error_code(), "malformed_request");
}

#[tokio::test]
async fn expression_and_script_sandboxes_have_no_process_file_or_network_access() {
    let app = TestApp::memory().await;
    let cookie = app.setup().await;

    let expression = r#"{{ [
        typeof require,
        typeof process,
        typeof fetch,
        typeof Deno,
        typeof Bun,
        typeof module,
        typeof globalThis.process,
        (function () { try { return Function('return typeof process')(); } catch (e) { return 'blocked'; } })(),
        (function () { try { return String(this.constructor.constructor('return typeof process')()); } catch (e) { return 'blocked'; } })()
    ].join('|') }}"#;
    let preview = app
        .call(Method::POST, "/api/expressions/preview")
        .session(&cookie)
        .json(json!({ "expression": expression }))
        .send()
        .await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.text);
    assert_eq!(preview.json["ok"], json!(true), "{}", preview.text);
    let value = preview.json["value"].as_str().expect("string result");
    let parts: Vec<&str> = value.split('|').collect();
    assert_eq!(parts.len(), 9, "{value}");
    for part in &parts[..8] {
        assert!(
            *part == "undefined" || *part == "blocked",
            "unexpected sandbox global: {value}"
        );
    }
    assert!(
        parts[8] == "undefined" || parts[8] == "blocked",
        "constructor escape worked: {value}"
    );

    let code = r#"
        console.log(String(typeof require));
        return {
            requireType: String(typeof require),
            processType: String(typeof process),
            fetchType: String(typeof fetch),
            moduleType: String(typeof module),
            osType: String(typeof globalThis.os),
            stdType: String(typeof globalThis.std),
            consoleType: String(typeof console.log)
        };
    "#;
    let draft = workflow(
        "Sandbox",
        vec![
            node("start", "trigger.manual", json!({})),
            node(
                "script",
                "action.script",
                json!({ "mode": "all", "code": code }),
            ),
        ],
        vec![edge("start", "script")],
    );
    let id = app.create_workflow(&cookie, draft).await;
    let run = app.run_draft(&cookie, &id, json!({})).await;
    let detail = app.wait_terminal(&cookie, run).await;
    assert_eq!(detail["status"], json!("success"), "{detail}");
    let step_exists = detail["steps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|step| step["node_id"] == json!("script"));
    assert!(step_exists, "script step missing: {detail}");
    let data = app
        .call(Method::GET, &format!("/api/runs/{run}/steps/script/data"))
        .cookie(&cookie)
        .send()
        .await;
    assert_eq!(data.status, StatusCode::OK, "{}", data.text);
    let output = &data.json["output"]["main"][0]["json"];
    for key in [
        "requireType",
        "processType",
        "fetchType",
        "moduleType",
        "osType",
        "stdType",
    ] {
        assert_eq!(output[key], json!("undefined"), "key {key}: {output}");
    }
    assert_eq!(output["consoleType"], json!("function"));
    assert!(detail.to_string().contains("undefined"));
}
