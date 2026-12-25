//! Integration tests for the public form pages.

use std::time::Duration;

use axum::http::{Method, StatusCode, header::HeaderName};
use ironpipe_core::{
    Clock, NodeSpec, RunMode, RunStatus, Workflow,
    store::{RunStore, TriggerKind, WorkflowStore},
    testkit::WorkflowBuilder,
};
use serde_json::{Value, json};

use crate::support::{TestApp, run_ids};

const PATH: &str = "contact";

fn field(key: &str, label: &str, kind: &str) -> Value {
    json!({
        "key": key,
        "label": label,
        "type": kind,
        "required": false,
        "placeholder": "",
        "options": []
    })
}

fn params(fields: Vec<Value>, ending: &str) -> Value {
    json!({
        "path": PATH,
        "title": "Contact us",
        "description": "Tell us what you need.",
        "fields": fields,
        "ending": ending,
        "ending_message": "Thanks! We got it.",
        "ending_url": "https://example.com/thanks",
        "submit_label": "Send"
    })
}

fn form_workflow(params: &Value, with_reply: Option<&str>) -> Workflow {
    let mut builder = WorkflowBuilder::new("Contact form")
        .spec(NodeSpec::new("form", "trigger.form").with_params(params.clone()));
    if let Some(value) = with_reply {
        builder = builder
            .spec(NodeSpec::new("reply", "logic.set").with_params(json!({
                "mode": "add_replace",
                "fields": [{ "path": "text", "type": "string", "value": value }]
            })))
            .edge("form", "reply");
    }
    builder.build()
}

async fn publish(
    app: &TestApp,
    params: &Value,
    with_reply: Option<&str>,
) -> ironpipe_core::WorkflowId {
    app.publish_one(
        form_workflow(params, with_reply),
        "form",
        TriggerKind::Form,
        PATH,
    )
    .await
}

fn done_token(location: &str) -> String {
    location
        .split_once("done=")
        .expect("done token in location")
        .1
        .to_owned()
}

#[tokio::test]
async fn form_renders_every_field_type_and_escapes_all_owner_text() {
    let app = TestApp::new().await;
    let xss = "\"><script>alert('xss')</script>";
    let mut fields = vec![
        field("name", &format!("Name {xss}"), "text"),
        field("bio", &format!("Bio {xss}"), "long_text"),
        field("email", "Email", "email"),
        field("age", "Age", "number"),
        field("when", "Date", "date"),
    ];
    fields.push(json!({
        "key": format!("choice{xss}"),
        "label": format!("Choice {xss}"),
        "type": "select",
        "required": false,
        "placeholder": format!("Pick {xss}"),
        "options": [format!("Good {xss}"), format!("Bad <b>{xss}</b>")]
    }));
    fields.push(field("agree", &format!("Agree {xss}"), "checkbox"));
    fields.push(json!({
        "key": "token",
        "label": format!("Hidden {xss}"),
        "type": "hidden",
        "required": false,
        "placeholder": format!("default {xss}"),
        "options": []
    }));
    let params = json!({
        "path": PATH,
        "title": format!("Title {xss}"),
        "description": format!("Description {xss}"),
        "fields": fields,
        "ending": "message",
        "ending_message": format!("Message {xss}"),
        "ending_url": "",
        "submit_label": format!("Submit {xss}")
    });
    publish(&app, &params, None).await;

    let response = app.get(&format!("/form/{PATH}")).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text);
    let csp = response
        .header(HeaderName::from_static("content-security-policy"))
        .unwrap();
    assert!(csp.contains("default-src 'none'"), "{csp}");
    assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
    assert!(!csp.contains("script-src"), "{csp}");
    assert_eq!(
        response
            .header(HeaderName::from_static("cache-control"))
            .as_deref(),
        Some("no-store")
    );
    assert_eq!(
        response
            .header(HeaderName::from_static("x-content-type-options"))
            .as_deref(),
        Some("nosniff")
    );
    let text = response.text;
    assert!(!text.contains("<script"), "{text}");
    assert!(!text.contains("<b>"), "{}", text);
    assert!(!text.contains("onerror="), "{}", text);
    assert!(text.contains("&lt;script&gt;alert(&#39;xss&#39;)&lt;/script&gt;"));
    // Every field type is rendered with the expected control.
    assert!(text.contains("type=\"text\""));
    assert!(text.contains("<textarea"));
    assert!(text.contains("type=\"email\""));
    assert!(text.contains("type=\"number\""));
    assert!(text.contains("type=\"date\""));
    assert!(text.contains("<select"));
    assert!(text.contains("<option value=\"Good "));
    assert!(text.contains("type=\"checkbox\""));
    assert!(text.contains("type=\"hidden\""));
    assert!(text.contains(">Pick &quot;&gt;&lt;script&gt;"));
    // Every visible field has an explicit label linked to its input id.
    assert!(text.contains("<label for=\"field-0\">Name "));
    assert!(text.contains("id=\"field-0\""));
    assert!(text.contains("<label class=\"check-label\" for=\"field-6\">"));
    assert!(text.contains("class=\"hp\""));
    assert!(text.contains("name=\"__ironpipe_hp\""));
    assert!(text.contains("tabindex=\"-1\""));
}

#[tokio::test]
async fn form_validation_keeps_values_shows_accessible_errors_and_runs_once() {
    let app = TestApp::new().await;
    let fields = vec![
        json!({
            "key": "name",
            "label": "Name",
            "type": "text",
            "required": true,
            "placeholder": "Your name",
            "options": []
        }),
        field("email", "Email", "email"),
        field("age", "Age", "number"),
        field("when", "Date", "date"),
        json!({
            "key": "choice",
            "label": "Choice",
            "type": "select",
            "required": false,
            "placeholder": "",
            "options": ["one", "two"]
        }),
        json!({
            "key": "agree",
            "label": "I agree",
            "type": "checkbox",
            "required": true,
            "placeholder": "",
            "options": []
        }),
        field("notes", "Notes", "long_text"),
        json!({
            "key": "source",
            "label": "Source",
            "type": "hidden",
            "required": false,
            "placeholder": "web",
            "options": []
        }),
    ];
    let workflow_id = publish(&app, &params(fields, "message"), None).await;

    let bad = app
        .call(Method::POST, &format!("/form/{PATH}"))
        .form(&[
            ("email", "not-an-email"),
            ("age", "abc"),
            ("when", "2026-13-40"),
            ("choice", "nope"),
            ("notes", "Keep <img src=x onerror=alert(1)> typed"),
            ("source", "hidden<script>"),
        ])
        .send()
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", bad.text);
    let text = bad.text;
    assert!(text.contains("Enter a value."), "{}", text);
    assert!(text.contains("Enter an email address like name@example.com."));
    assert!(text.contains("Enter a number."));
    assert!(text.contains("Enter a date as year-month-day."));
    assert!(text.contains("Check this box to continue."));
    assert!(text.contains("value=\"not-an-email\""));
    assert!(text.contains("value=\"abc\""));
    assert!(text.contains("value=\"2026-13-40\""));
    assert!(text.contains("Keep &lt;img src=x onerror=alert(1)&gt; typed"));
    assert!(text.contains("value=\"hidden&lt;script&gt;\""));
    assert!(!text.contains("<img src=x"));
    assert!(!text.contains("hidden<script>"));
    assert!(text.contains("aria-invalid=\"true\""));
    assert!(text.contains("aria-describedby=\"field-0-error\""));
    assert!(text.contains("id=\"field-0-error\""));
    assert!(text.contains("role=\"alert\""));
    assert!(text.contains("href=\"#field-0\""));
    assert!(text.contains("method=\"post\" action=\"/form/contact\""));

    let good = app
        .call(Method::POST, &format!("/form/{PATH}"))
        .form(&[
            ("name", "Ada <script>alert(1)</script>"),
            ("email", "ada@example.com"),
            ("age", "42.5"),
            ("when", "2026-12-25"),
            ("choice", "two"),
            ("agree", "1"),
            ("notes", "Hello\nworld"),
            ("source", "newsletter"),
        ])
        .send()
        .await;
    assert_eq!(good.status, StatusCode::SEE_OTHER, "{}", good.text);
    let location = good.location().expect("redirect location");
    assert!(
        location.starts_with(&format!("/form/{PATH}?done=")),
        "{location}"
    );
    let token = done_token(&location);
    assert!(token.len() >= 32);

    let runs = run_ids(&app, workflow_id).await;
    assert_eq!(runs.len(), 1);
    let stored = app.store.load_run(runs[0]).await.unwrap().unwrap();
    assert_eq!(stored.run.status, RunStatus::Success);
    assert_eq!(stored.run.run.mode, RunMode::Published);
    assert_eq!(stored.run.run.trigger_node, "form");
    assert!(stored.run.run.version_id.is_some());
    let item = &stored.run.run.input[0].json;
    assert_eq!(item["name"], json!("Ada <script>alert(1)</script>"));
    assert_eq!(item["email"], json!("ada@example.com"));
    assert_eq!(item["age"], json!(42.5));
    assert_eq!(item["when"], json!("2026-12-25"));
    assert_eq!(item["choice"], json!("two"));
    assert_eq!(item["agree"], json!(true));
    assert_eq!(item["notes"], json!("Hello\nworld"));
    assert_eq!(item["source"], json!("newsletter"));

    let confirmation = app.get(&location).await;
    assert_eq!(confirmation.status, StatusCode::OK, "{}", confirmation.text);
    assert!(confirmation.text.contains("Thanks! We got it."));
    assert!(!confirmation.text.contains("<form"));

    // Refreshing the confirmation page does not start another run.
    let refreshed = app.get(&location).await;
    assert_eq!(refreshed.status, StatusCode::OK);
    assert!(refreshed.text.contains("Thanks! We got it."));
    assert_eq!(run_ids(&app, workflow_id).await.len(), 1);
    let form_again = app.get(&format!("/form/{PATH}")).await;
    assert_eq!(form_again.status, StatusCode::OK);
    assert_eq!(run_ids(&app, workflow_id).await.len(), 1);
}

#[tokio::test]
async fn form_endings_redirect_and_show_last_step_output_escaped() {
    let app = TestApp::new().await;
    let fields = vec![json!({
        "key": "name",
        "label": "Name",
        "type": "text",
        "required": true,
        "placeholder": "",
        "options": []
    })];
    let mut redirect_params = params(fields.clone(), "redirect");
    redirect_params["ending_url"] = json!("https://example.com/thanks?x=1&y=2");
    let redirect_id = publish(&app, &redirect_params, None).await;
    let response = app
        .call(Method::POST, &format!("/form/{PATH}"))
        .form(&[("name", "Ada")])
        .send()
        .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    assert_eq!(
        response.location().as_deref(),
        Some("https://example.com/thanks?x=1&y=2")
    );
    assert_eq!(run_ids(&app, redirect_id).await.len(), 1);

    let mut last_params = params(fields, "last_step");
    last_params["path"] = json!("result");
    last_params["title"] = json!("Result form");
    let last_workflow = app
        .publish_one(
            form_workflow(&last_params, Some("Result for {{ $json.name }}")),
            "form",
            TriggerKind::Form,
            "result",
        )
        .await;
    let response = app
        .call(Method::POST, "/form/result")
        .form(&[("name", "<b>Ada</b>")])
        .send()
        .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER, "{}", response.text);
    let location = response.location().expect("location");
    assert!(location.starts_with("/form/result?done="), "{location}");
    let page = app.get(&location).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text);
    assert!(page.text.contains("class=\"output\""), "{}", page.text);
    assert!(
        page.text.contains("Result for &lt;b&gt;Ada&lt;/b&gt;"),
        "{}",
        page.text
    );
    assert!(!page.text.contains("<b>Ada</b>"));
    assert_eq!(run_ids(&app, last_workflow).await.len(), 1);
    let again = app.get(&location).await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(run_ids(&app, last_workflow).await.len(), 1);
}

#[tokio::test]
async fn form_workflow_failure_shows_an_error_without_resubmitting_on_refresh() {
    let app = TestApp::new().await;
    let fields = vec![json!({
        "key": "name",
        "label": "Name",
        "type": "text",
        "required": true,
        "placeholder": "",
        "options": []
    })];
    let workflow = WorkflowBuilder::new("Failing form")
        .spec(NodeSpec::new("form", "trigger.form").with_params(params(fields, "message")))
        .spec(NodeSpec::new("stop", "logic.stop").with_params(json!({
            "message": "Stopped by test",
            "code": "stopped"
        })))
        .edge("form", "stop")
        .build();
    let id = app
        .publish_one(workflow, "form", TriggerKind::Form, PATH)
        .await;
    let response = app
        .call(Method::POST, &format!("/form/{PATH}"))
        .form(&[("name", "Ada")])
        .send()
        .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER, "{}", response.text);
    let location = response.location().expect("location");
    let page = app.get(&location).await;
    assert_eq!(
        page.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "{}",
        page.text
    );
    assert!(page.text.contains("The form could not be submitted."));
    assert!(page.text.contains("role=\"alert\""));
    assert!(page.text.contains("value=\"Ada\""));
    assert!(
        page.text
            .contains("<form method=\"post\" action=\"/form/contact\">")
    );
    assert_eq!(run_ids(&app, id).await.len(), 1);
    let refresh = app.get(&location).await;
    assert_eq!(refresh.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(run_ids(&app, id).await.len(), 1);
}

#[tokio::test]
async fn form_honeypot_rate_limit_and_body_limit() {
    let app = TestApp::new().await;
    let fields = vec![json!({
        "key": "name",
        "label": "Name",
        "type": "text",
        "required": true,
        "placeholder": "",
        "options": []
    })];
    let id = publish(&app, &params(fields, "message"), None).await;

    let spam = app
        .call(Method::POST, &format!("/form/{PATH}"))
        .form(&[("name", "Bot"), ("__ironpipe_hp", "http://spam.example")])
        .send()
        .await;
    assert_eq!(spam.status, StatusCode::SEE_OTHER, "{}", spam.text);
    assert_eq!(run_ids(&app, id).await.len(), 0);
    app.clock.advance(Duration::from_secs(61));

    for _ in 0..10 {
        let invalid = app
            .call(Method::POST, &format!("/form/{PATH}"))
            .form(&[("name", "")])
            .send()
            .await;
        assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let limited = app
        .call(Method::POST, &format!("/form/{PATH}"))
        .form(&[("name", "Ada")])
        .send()
        .await;
    assert_eq!(
        limited.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{}",
        limited.text
    );
    assert!(limited.text.contains("Too many submissions."));
    assert!(
        limited
            .header(HeaderName::from_static("retry-after"))
            .is_some()
    );
    assert_eq!(run_ids(&app, id).await.len(), 0);

    app.clock.advance(Duration::from_secs(61));
    let recovered = app
        .call(Method::POST, &format!("/form/{PATH}"))
        .form(&[("name", "")])
        .send()
        .await;
    assert_eq!(recovered.status, StatusCode::UNPROCESSABLE_ENTITY);

    let big = app
        .call(Method::POST, &format!("/form/{PATH}"))
        .body_bytes(
            format!("name={}", "x".repeat(80_000)).into_bytes(),
            "application/x-www-form-urlencoded",
        )
        .send()
        .await;
    assert_eq!(big.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn form_branding_and_responsive_accessibility_markup() {
    let app = TestApp::new().await;
    let fields = vec![json!({
        "key": "name",
        "label": "Name",
        "type": "text",
        "required": true,
        "placeholder": "Your name",
        "options": []
    })];
    publish(&app, &params(fields, "message"), None).await;
    app.set_setting("public_title", json!("Help <script>alert(1)</script> desk"))
        .await;
    app.set_setting("public_logo", json!("/logo.png")).await;
    app.set_setting("public_primary_color", json!("#ffff00"))
        .await;

    let response = app.get(&format!("/form/{PATH}")).await;
    assert_eq!(response.status, StatusCode::OK);
    let text = response.text;
    assert!(text.contains("Help &lt;script&gt;alert(1)&lt;/script&gt; desk"));
    assert!(!text.contains("<script"));
    assert!(text.contains("<img class=\"logo\" src=\"/logo.png\" alt=\"\">"));
    assert!(text.contains("--primary:#ffff00"));
    assert!(text.contains("--primary-foreground:#000000"));
    assert!(text.contains("<html lang=\"en\">"));
    assert!(text.contains("name=\"viewport\""));
    assert!(text.contains("Skip to content"));
    assert!(text.contains("max-width: 560px"));
    assert!(text.contains("@media (max-width: 480px)"));
    assert!(text.contains(":focus-visible"));
    assert!(text.contains("prefers-reduced-motion"));
    assert!(text.contains("required"));
    assert!(text.contains("aria-label") || text.contains("<label for=\"field-0\">"));

    // Invalid branding values are ignored rather than emitted.
    app.set_setting("public_logo", json!("javascript:alert(1)"))
        .await;
    app.set_setting("public_primary_color", json!("not-a-color"))
        .await;
    let fallback = app.get(&format!("/form/{PATH}")).await;
    assert!(!fallback.text.contains("javascript:alert"));
    assert!(!fallback.text.contains("--primary:not-a-color"));
}

#[tokio::test]
async fn form_honeypot_does_not_collide_with_a_website_field() {
    let app = TestApp::new().await;
    let fields = vec![
        json!({
            "key": "name",
            "label": "Name",
            "type": "text",
            "required": true,
            "placeholder": "",
            "options": []
        }),
        json!({
            "key": "website",
            "label": "Website",
            "type": "text",
            "required": true,
            "placeholder": "https://example.com",
            "options": []
        }),
        json!({
            "key": "__ironpipe_hp",
            "label": "Reserved",
            "type": "text",
            "required": false,
            "placeholder": "",
            "options": []
        }),
    ];
    let workflow_id = publish(&app, &params(fields, "message"), None).await;
    let page = app.get(&format!("/form/{PATH}")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(
        page.text.matches("name=\"website\"").count(),
        1,
        "{}",
        page.text
    );
    assert_eq!(page.text.matches("name=\"__ironpipe_hp\"").count(), 1);
    assert!(!page.text.contains("Reserved"));

    let response = app
        .call(Method::POST, &format!("/form/{PATH}"))
        .form(&[("name", "Ada"), ("website", "https://ada.example")])
        .send()
        .await;
    assert_eq!(response.status, StatusCode::SEE_OTHER, "{}", response.text);
    let runs = run_ids(&app, workflow_id).await;
    assert_eq!(runs.len(), 1);
    let stored = app.store.load_run(runs[0]).await.unwrap().unwrap();
    assert_eq!(
        stored.run.run.input[0].json["website"],
        json!("https://ada.example")
    );
    assert!(!stored.run.run.input[0].json.contains_key("__ironpipe_hp"));
}

#[tokio::test]
async fn unknown_form_path_returns_a_not_found_page() {
    let app = TestApp::new().await;
    let response = app.get("/form/missing").await;
    assert_eq!(response.status, StatusCode::NOT_FOUND);
    assert!(response.text.contains("Page not found"));
    assert!(
        response
            .header(HeaderName::from_static("content-type"))
            .unwrap_or_default()
            .contains("text/html")
    );

    let fields = vec![field("name", "Name", "text")];
    let workflow = publish(&app, &params(fields, "message"), None).await;
    app.store
        .unpublish(workflow, app.clock.now())
        .await
        .unwrap();
    let unpublished = app.get(&format!("/form/{PATH}")).await;
    assert_eq!(unpublished.status, StatusCode::NOT_FOUND);
}
