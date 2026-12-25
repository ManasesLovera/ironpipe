//! The `logic.approval` step.
//!
//! Shows an approval page with a message, optional details, two buttons, and an
//! optional comment field, then suspends the workflow. An approved or rejected
//! decision emits the input items on the matching output with an `approval` object
//! added: `{ "decision": "approved" | "rejected", "comment": string | null }`. A
//! timeout emits them on `timeout` with decision `timeout`.
//!
//! Before suspending, the step creates its resume link, adds it to the step log so
//! the owner sees it in the run detail, and delivers it as configured: in the
//! webhook response, or with an HTTP POST to a notification address, optionally
//! authenticated with a credential.

use ironpipe_core::{
    Item, JsonMap, LogLevel, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup,
    NodeOutcome, NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, ResumeData, SuspendKind,
    SuspendRequest, async_trait,
};
use serde_json::{Value, json};

use super::wait::{deliver_resume_link, delivery_fields, optional_timeout_wake, validate_delivery};

/// The approval output port.
const APPROVED_PORT: &str = "approved";
/// The rejection output port.
const REJECTED_PORT: &str = "rejected";
/// The timeout output port.
const TIMEOUT_PORT: &str = "timeout";

const DEFAULT_MESSAGE: &str = "Approval needed";
const DEFAULT_APPROVE_LABEL: &str = "Approve";
const DEFAULT_REJECT_LABEL: &str = "Reject";

struct ApprovalNode {
    descriptor: NodeDescriptor,
}

impl ApprovalNode {
    fn new() -> Self {
        let message = ParamField::new("message", "Message", ParamKind::LongText)
            .required()
            .default_value(DEFAULT_MESSAGE)
            .expressions()
            .once()
            .help("Shown as the heading of the approval page.");

        let details = ParamField::new("details", "Details", ParamKind::LongText)
            .default_value("")
            .expressions()
            .once()
            .help("Extra text shown below the message, such as the items being approved.");

        let allow_comment =
            ParamField::new("allow_comment", "Ask for a comment", ParamKind::Boolean)
                .default_value(true)
                .help("Shows an optional comment field below the buttons.");

        let approve_label =
            ParamField::new("approve_label", "Approve button label", ParamKind::Text)
                .default_value(DEFAULT_APPROVE_LABEL)
                .expressions()
                .once();

        let reject_label = ParamField::new("reject_label", "Reject button label", ParamKind::Text)
            .default_value(DEFAULT_REJECT_LABEL)
            .expressions()
            .once();

        let timeout_ms = ParamField::new("timeout_ms", "Timeout", ParamKind::Duration)
            .default_value(0)
            .expressions()
            .once()
            .help("Optional. After this many milliseconds, emit on the timeout output. 0 waits without a timeout.");

        let mut params = vec![
            message,
            details,
            allow_comment,
            approve_label,
            reject_label,
            timeout_ms,
        ];
        params.extend(delivery_fields());

        Self {
            descriptor: NodeDescriptor {
                node_type: "logic.approval",
                version: 1,
                name: "Approval",
                description: "Pauses until someone approves or rejects the workflow.",
                group: NodeGroup::Logic,
                icon: "user-check",
                inputs: vec![MAIN_PORT],
                params,
                safe_to_repeat: true,
            },
        }
    }
}

fn cancelled_error() -> NodeError {
    NodeError::new("cancelled", "The step was cancelled.")
}

fn is_expression(value: &Value) -> bool {
    value.as_str().is_some_and(|text| text.contains("{{"))
}

fn string_param(params: &Value, key: &str, default: &str) -> String {
    params
        .get(key)
        .and_then(Value::as_str)
        .map_or_else(|| default.to_owned(), str::to_owned)
}

fn with_approval(items: Vec<Item>, decision: &str, comment: Value) -> Vec<Item> {
    let approval = json!({ "decision": decision, "comment": comment });
    if items.is_empty() {
        let mut map = JsonMap::new();
        map.insert("approval".to_owned(), approval);
        return vec![Item::new(map)];
    }
    items
        .into_iter()
        .map(|mut item| {
            item.json.insert("approval".to_owned(), approval.clone());
            item
        })
        .collect()
}

fn decision_output(items: Vec<Item>, decision: &str, comment: Value) -> NodeOutcome {
    let port = match decision {
        "approved" => APPROVED_PORT,
        "rejected" => REJECTED_PORT,
        _ => TIMEOUT_PORT,
    };
    NodeOutcome::Output(PortMap::from([(
        port.to_owned(),
        with_approval(items, decision, comment),
    )]))
}

#[async_trait]
impl Node for ApprovalNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let Some(object) = params.as_object() else {
            return issues;
        };
        match object.get("message") {
            None | Some(Value::Null) => {}
            Some(value) if is_expression(value) => {}
            Some(Value::String(message)) if message.trim().is_empty() => {
                issues.push(ParamIssue::new(
                    "message",
                    "Enter a message for the approver.",
                ));
            }
            Some(Value::String(_)) => {}
            Some(_) => issues.push(ParamIssue::new("message", "The message must be text.")),
        }
        for (key, label, default) in [
            (
                "approve_label",
                "Approve button label",
                DEFAULT_APPROVE_LABEL,
            ),
            ("reject_label", "Reject button label", DEFAULT_REJECT_LABEL),
        ] {
            match object.get(key) {
                None | Some(Value::Null) => {}
                Some(value) if is_expression(value) => {}
                Some(Value::String(text)) if text.trim().is_empty() => {
                    issues.push(ParamIssue::new(
                        key,
                        format!("Enter a label, or leave the default {default:?}."),
                    ));
                }
                Some(Value::String(_)) => {}
                Some(_) => issues.push(ParamIssue::new(key, format!("{} must be text.", label))),
            }
        }
        if let Some(value) = object.get("timeout_ms")
            && !is_expression(value)
            && value.as_u64().is_none()
        {
            issues.push(ParamIssue::new(
                "timeout_ms",
                "The timeout must be a whole number of milliseconds.",
            ));
        }
        validate_delivery(object, &mut issues);
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![
            APPROVED_PORT.to_owned(),
            REJECTED_PORT.to_owned(),
            TIMEOUT_PORT.to_owned(),
        ]
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        _input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let params = ctx.params(0).await?;
        let wake_at = optional_timeout_wake(ctx, &params).await?;
        let url = ctx.resume_url().await?;
        deliver_resume_link(ctx, &params, &url, "approval", wake_at).await?;
        let message = {
            let text = string_param(&params, "message", DEFAULT_MESSAGE);
            if text.trim().is_empty() {
                DEFAULT_MESSAGE.to_owned()
            } else {
                text
            }
        };
        let details = string_param(&params, "details", "");
        let allow_comment = params
            .get("allow_comment")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let approve_label = {
            let text = string_param(&params, "approve_label", DEFAULT_APPROVE_LABEL);
            let trimmed = text.trim();
            if trimmed.is_empty() {
                DEFAULT_APPROVE_LABEL.to_owned()
            } else {
                trimmed.to_owned()
            }
        };
        let reject_label = {
            let text = string_param(&params, "reject_label", DEFAULT_REJECT_LABEL);
            let trimmed = text.trim();
            if trimmed.is_empty() {
                DEFAULT_REJECT_LABEL.to_owned()
            } else {
                trimmed.to_owned()
            }
        };
        let page = json!({
            "kind": "approval",
            "message": message,
            "details": details,
            "allow_comment": allow_comment,
            "approve_label": approve_label,
            "reject_label": reject_label,
            "expires_at": wake_at.map(|time| time.to_rfc3339()),
        });
        Ok(NodeOutcome::Suspend(SuspendRequest {
            kind: SuspendKind::Approval,
            wake_at,
            page,
        }))
    }

    async fn resume(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
        data: ResumeData,
    ) -> Result<NodeOutcome, NodeError> {
        if ctx.cancelled().is_cancelled() {
            return Err(cancelled_error());
        }
        let mut input = input;
        let items = input.remove(MAIN_PORT).unwrap_or_default();
        match data {
            ResumeData::TimedOut => {
                ctx.log(
                    LogLevel::Info,
                    "The approval timed out before anyone decided.",
                );
                Ok(decision_output(items, "timeout", Value::Null))
            }
            ResumeData::Submitted(value) => {
                let Some(object) = value.as_object() else {
                    return Err(NodeError::new(
                        "invalid_resume",
                        "The approval decision must be an object with a decision and an optional comment.",
                    ));
                };
                let decision = match object.get("decision").and_then(Value::as_str) {
                    Some(decision @ ("approved" | "rejected")) => decision,
                    _ => {
                        return Err(NodeError::new(
                            "invalid_resume",
                            "The approval decision must be approved or rejected.",
                        ));
                    }
                };
                let comment = match object.get("comment") {
                    None | Some(Value::Null) => Value::Null,
                    Some(Value::String(text)) => Value::String(text.clone()),
                    Some(_) => {
                        return Err(NodeError::new(
                            "invalid_resume",
                            "The approval comment must be text.",
                        ));
                    }
                };
                ctx.log(LogLevel::Info, &format!("The approval was {decision}."));
                Ok(decision_output(items, decision, comment))
            }
            ResumeData::Timer | ResumeData::ChildFinished(_) => Err(NodeError::new(
                "unexpected_resume",
                "The Approval step can only continue with a decision or a timeout.",
            )),
        }
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(ApprovalNode::new());
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Arc;

    use chrono::{DateTime, TimeDelta, Utc};
    use ironpipe_core::{
        NodeSpec,
        testkit::{FakeClock, FakeContext},
    };

    use super::*;
    use ironpipe_core::ResponseBody;

    fn item(value: Value) -> Item {
        Item::new(value.as_object().unwrap().clone())
    }

    fn main_input(items: Vec<Item>) -> PortMap {
        PortMap::from([(MAIN_PORT.to_owned(), items)])
    }

    fn context(node: &ApprovalNode, params: Value, clock: DateTime<Utc>) -> FakeContext {
        let fake = Arc::new(FakeClock::new(clock));
        FakeContext::builder(NodeSpec::new("a", "logic.approval").with_params(params))
            .descriptor(node.descriptor())
            .items(vec![item(json!({ "order": 1 }))])
            .clock(fake)
            .build()
    }

    #[test]
    fn descriptor_lists_the_three_outputs_and_settings() {
        let node = ApprovalNode::new();
        let descriptor = node.descriptor();
        assert_eq!(descriptor.node_type, "logic.approval");
        assert_eq!(descriptor.group, NodeGroup::Logic);
        assert!(descriptor.safe_to_repeat);
        assert_eq!(
            node.outputs(&json!({})),
            vec!["approved", "rejected", "timeout"]
        );
        let keys: Vec<&str> = descriptor.params.iter().map(|field| field.key).collect();
        for expected in [
            "message",
            "details",
            "allow_comment",
            "approve_label",
            "reject_label",
            "timeout_ms",
            "notify",
        ] {
            assert!(keys.contains(&expected), "missing param {expected}");
        }
    }

    #[test]
    fn validate_rejects_empty_labels_and_bad_delivery() {
        let node = ApprovalNode::new();
        assert!(
            node.validate(&json!({ "message": "  " }))
                .iter()
                .any(|issue| issue.path == "message")
        );
        assert!(
            node.validate(&json!({ "approve_label": "" }))
                .iter()
                .any(|issue| issue.path == "approve_label")
        );
        assert!(
            node.validate(&json!({ "timeout_ms": -1 }))
                .iter()
                .any(|issue| issue.path == "timeout_ms")
        );
        assert!(
            node.validate(&json!({
                "notify": "http",
                "notify_url": "https://example.com/hook",
                "notify_auth": "basic"
            }))
            .iter()
            .any(|issue| issue.path == "notify_basic")
        );
    }

    #[tokio::test]
    async fn suspends_with_the_page_details_and_timeout() {
        let node = ApprovalNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let ctx = context(
            &node,
            json!({
                "message": "Approve order {{ $json.order }}?",
                "details": "Total: 100",
                "allow_comment": false,
                "approve_label": "Ship it",
                "reject_label": "Hold",
                "timeout_ms": 60_000
            }),
            start,
        );
        let NodeOutcome::Suspend(request) = node.execute(&ctx, main_input(vec![])).await.unwrap()
        else {
            panic!("expected suspend");
        };
        assert_eq!(request.kind, SuspendKind::Approval);
        assert_eq!(
            request.wake_at,
            Some(start + TimeDelta::milliseconds(60_000))
        );
        assert_eq!(request.page["message"], "Approve order 1?");
        assert_eq!(request.page["details"], "Total: 100");
        assert_eq!(request.page["allow_comment"], false);
        assert_eq!(request.page["approve_label"], "Ship it");
        assert_eq!(request.page["reject_label"], "Hold");
        assert_eq!(
            request.page["expires_at"],
            (start + TimeDelta::milliseconds(60_000)).to_rfc3339()
        );
        assert!(
            ctx.logs()
                .iter()
                .any(|entry| entry.message.contains("/resume/test-a"))
        );
    }

    #[tokio::test]
    async fn webhook_delivery_answers_the_trigger_before_pausing() {
        let node = ApprovalNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let ctx = context(
            &node,
            json!({ "message": "Approve?", "notify": "webhook" }),
            start,
        );
        let outcome = node.execute(&ctx, main_input(vec![])).await.unwrap();
        assert!(matches!(outcome, NodeOutcome::Suspend(_)));
        let responses = ctx.responses();
        assert_eq!(responses.len(), 1);
        let ResponseBody::Json(body) = &responses[0].body else {
            panic!("expected a JSON body");
        };
        assert!(
            body["resume_url"]
                .as_str()
                .is_some_and(|url| url.ends_with("/resume/test-a"))
        );
        assert_eq!(body["kind"], "approval");
    }

    #[tokio::test]
    async fn approved_and_rejected_decisions_emit_on_their_ports() {
        let node = ApprovalNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let ctx = context(&node, json!({ "message": "Approve?" }), start);
        let items = vec![item(json!({ "order": 1 }))];
        let NodeOutcome::Output(ports) = node
            .resume(
                &ctx,
                main_input(items.clone()),
                ResumeData::Submitted(json!({ "decision": "approved", "comment": "Looks good" })),
            )
            .await
            .unwrap()
        else {
            panic!("expected output");
        };
        assert!(ports.contains_key("approved"));
        assert!(!ports.contains_key("rejected"));
        assert_eq!(
            Value::Object(ports["approved"][0].json.clone()),
            json!({
                "order": 1,
                "approval": { "decision": "approved", "comment": "Looks good" }
            })
        );

        let NodeOutcome::Output(ports) = node
            .resume(
                &ctx,
                main_input(items),
                ResumeData::Submitted(json!({ "decision": "rejected" })),
            )
            .await
            .unwrap()
        else {
            panic!("expected output");
        };
        assert!(ports.contains_key("rejected"));
        assert_eq!(
            ports["rejected"][0].json["approval"]["comment"],
            Value::Null
        );
    }

    #[tokio::test]
    async fn timeout_emits_on_the_timeout_port_without_input_items() {
        let node = ApprovalNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let ctx = context(&node, json!({ "message": "Approve?" }), start);
        let NodeOutcome::Output(ports) = node
            .resume(&ctx, main_input(vec![]), ResumeData::TimedOut)
            .await
            .unwrap()
        else {
            panic!("expected output");
        };
        assert_eq!(
            Value::Object(ports["timeout"][0].json.clone()),
            json!({ "approval": { "decision": "timeout", "comment": null } })
        );
    }

    #[tokio::test]
    async fn rejects_invalid_resume_data() {
        let node = ApprovalNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let ctx = context(&node, json!({ "message": "Approve?" }), start);
        for data in [
            ResumeData::Submitted(json!({ "decision": "maybe" })),
            ResumeData::Submitted(json!("approved")),
            ResumeData::Submitted(json!({ "decision": "approved", "comment": 4 })),
            ResumeData::Timer,
            ResumeData::ChildFinished(Value::Null),
        ] {
            let error = node
                .resume(&ctx, main_input(vec![]), data)
                .await
                .unwrap_err();
            assert!(
                matches!(error.code.as_str(), "invalid_resume" | "unexpected_resume"),
                "unexpected code {}",
                error.code
            );
        }
    }

    #[tokio::test]
    async fn timeout_sets_the_wake_time() {
        let node = ApprovalNode::new();
        let start = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        let ctx = context(
            &node,
            json!({ "message": "Approve?", "timeout_ms": 1 }),
            start,
        );
        let NodeOutcome::Suspend(request) = node.execute(&ctx, main_input(vec![])).await.unwrap()
        else {
            panic!("expected suspend");
        };
        assert_eq!(request.wake_at, Some(start + TimeDelta::milliseconds(1)));
    }
}
