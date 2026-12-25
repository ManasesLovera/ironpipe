//! The `action.run_workflow` step.

use std::sync::Arc;

use futures_util::{StreamExt, TryStreamExt, stream};
use ironpipe_core::{
    ChildRun, Item, JsonMap, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup,
    NodeOutcome, NodeRegistry, ParamField, ParamIssue, ParamKind, PortMap, ResumeData,
    SelectOption, SuspendKind, SuspendRequest, WorkflowId, async_trait,
};
use serde_json::{Map, Value, json};

const MODE_ALL: &str = "all";
const MODE_EACH: &str = "each";
const DEFAULT_CONCURRENCY: u64 = 4;
const MAX_CONCURRENCY: u64 = 16;
const DEFAULT_WAIT: bool = true;

struct RunWorkflowNode {
    descriptor: NodeDescriptor,
}

impl RunWorkflowNode {
    fn new() -> Self {
        let params = vec![
            ParamField::new("workflow", "Workflow", ParamKind::Workflow)
                .required()
                .expressions()
                .help("The published workflow to run."),
            ParamField::new(
                "mode",
                "Mode",
                ParamKind::Select(vec![
                    SelectOption {
                        value: MODE_ALL,
                        label: "Once for all items",
                    },
                    SelectOption {
                        value: MODE_EACH,
                        label: "Once for each item",
                    },
                ]),
            )
            .required()
            .default_value(MODE_ALL)
            .help("Run the workflow once with all input items, or once for each item."),
            ParamField::new("wait", "Wait for completion", ParamKind::Boolean)
                .default_value(DEFAULT_WAIT)
                .help("Wait for the called workflow to finish before continuing."),
            ParamField::new("concurrency", "Concurrency", ParamKind::Number)
                .default_value(DEFAULT_CONCURRENCY)
                .show_when("mode", vec![json!(MODE_EACH)])
                .help(
                    "How many per-item calls start at once, from 1 to 16. Results keep item order.",
                ),
        ];
        Self {
            descriptor: NodeDescriptor {
                node_type: "action.run_workflow",
                version: 1,
                name: "Run workflow",
                description: "Run another published workflow.",
                group: NodeGroup::Action,
                icon: "workflow",
                inputs: vec![MAIN_PORT],
                params,
                safe_to_repeat: false,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    All,
    Each,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Settings {
    mode: Mode,
    wait: bool,
    concurrency: usize,
}

impl Settings {
    fn from_params(params: &Map<String, Value>) -> Result<Self, NodeError> {
        let mode = match params.get("mode") {
            None | Some(Value::Null) => Mode::All,
            Some(Value::String(mode)) if mode == MODE_ALL => Mode::All,
            Some(Value::String(mode)) if mode == MODE_EACH => Mode::Each,
            Some(_) => {
                return Err(invalid_params(
                    "Choose \"all\" to run once for all items or \"each\" to run once for each item.",
                ));
            }
        };
        let wait = match params.get("wait") {
            None | Some(Value::Null) => DEFAULT_WAIT,
            Some(Value::Bool(wait)) => *wait,
            Some(_) => return Err(invalid_params("Wait for completion must be true or false.")),
        };
        let concurrency = match params.get("concurrency") {
            None | Some(Value::Null) => DEFAULT_CONCURRENCY,
            Some(Value::Number(number)) => number.as_u64().ok_or_else(|| {
                invalid_params(format!(
                    "Concurrency must be a whole number from 1 to {MAX_CONCURRENCY}."
                ))
            })?,
            Some(_) => {
                return Err(invalid_params(format!(
                    "Concurrency must be a whole number from 1 to {MAX_CONCURRENCY}."
                )));
            }
        };
        if concurrency == 0 || concurrency > MAX_CONCURRENCY {
            return Err(invalid_params(format!(
                "Concurrency must be from 1 to {MAX_CONCURRENCY}."
            )));
        }
        Ok(Self {
            mode,
            wait,
            concurrency: usize::try_from(concurrency).unwrap_or(MAX_CONCURRENCY as usize),
        })
    }
}

fn invalid_params(message: impl Into<String>) -> NodeError {
    NodeError::new("invalid_params", message)
}

fn workflow_from_params(params: &Map<String, Value>) -> Result<WorkflowId, NodeError> {
    let Some(value) = params.get("workflow") else {
        return Err(NodeError::new(
            "invalid_workflow",
            "Choose a workflow to run.",
        ));
    };
    let Some(text) = value.as_str() else {
        return Err(NodeError::new(
            "invalid_workflow",
            "Choose a workflow to run.",
        ));
    };
    text.trim().parse::<WorkflowId>().map_err(|_| {
        NodeError::new(
            "invalid_workflow",
            format!("{text:?} is not a workflow. Choose a workflow to run."),
        )
    })
}

fn as_object(value: Value) -> Result<Map<String, Value>, NodeError> {
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(invalid_params("The step parameters must be an object.")),
    }
}

fn main_output(items: Vec<Item>) -> NodeOutcome {
    NodeOutcome::Output(PortMap::from([(MAIN_PORT.to_owned(), items)]))
}

fn run_id_item(run_id: ironpipe_core::RunId) -> Item {
    let mut map = JsonMap::new();
    map.insert("run_id".to_owned(), Value::String(run_id.to_string()));
    Item::new(map)
}

fn suspend_request(child_runs: usize) -> SuspendRequest {
    SuspendRequest {
        kind: SuspendKind::ChildRun,
        wake_at: None,
        page: json!({ "child_runs": child_runs }),
    }
}

/// The kinds of output a call to the child workflow can produce.
enum CallResult {
    Finished(Vec<Item>),
    Started(ironpipe_core::RunId),
    Waiting(ironpipe_core::RunId),
}

fn classify(child: ChildRun) -> CallResult {
    match child {
        ChildRun::Finished(items) => CallResult::Finished(items),
        ChildRun::Started(run_id) => CallResult::Started(run_id),
        ChildRun::Waiting(run_id) => CallResult::Waiting(run_id),
    }
}

fn continue_output(results: Vec<CallResult>) -> NodeOutcome {
    let mut items = Vec::new();
    for result in results {
        match result {
            CallResult::Finished(output) => items.extend(output),
            CallResult::Started(run_id) | CallResult::Waiting(run_id) => {
                items.push(run_id_item(run_id));
            }
        }
    }
    main_output(items)
}

fn waiting_count(results: &[CallResult]) -> usize {
    results
        .iter()
        .filter(|result| matches!(result, CallResult::Waiting(_)))
        .count()
}

fn child_failure(run_id: &str, error: Option<&Value>) -> NodeError {
    let code = error
        .and_then(|value| value.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("child_failed");
    let message = error
        .and_then(|value| value.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("The called workflow failed.");
    let step = error
        .and_then(|value| value.get("node_id"))
        .and_then(Value::as_str);
    let text = match step {
        Some(step) => {
            format!("The called workflow failed in run {run_id} at step {step}: {message}")
        }
        None => format!("The called workflow failed in run {run_id}: {message}"),
    };
    NodeError::new("child_failed", text).with_details(json!({
        "run_id": run_id,
        "node_id": step,
        "code": code,
    }))
}

fn parse_child_items(run_id: &str, output: Option<&Value>) -> Result<Vec<Item>, NodeError> {
    let Some(output) = output else {
        return Ok(Vec::new());
    };
    let Some(entries) = output.as_array() else {
        return Err(NodeError::new(
            "invalid_child_result",
            format!(
                "The called workflow's run {run_id} returned output that is not a list of items."
            ),
        ));
    };
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(map) = entry.as_object() else {
            return Err(NodeError::new(
                "invalid_child_result",
                format!(
                    "The called workflow's run {run_id} returned an item that is not an object."
                ),
            ));
        };
        items.push(Item::new(map.clone()));
    }
    Ok(items)
}

/// Turns the `children` list of [`ResumeData::ChildFinished`] into output items in the
/// order the children were started, or an error naming the failed child run and step.
fn results_from_children(value: &Value) -> Result<NodeOutcome, NodeError> {
    let Some(children) = value.get("children").and_then(Value::as_array) else {
        return Err(NodeError::new(
            "invalid_child_result",
            "The called workflow results are missing.",
        ));
    };
    let mut output = Vec::new();
    for child in children {
        let run_id = child
            .get("run_id")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let status = child
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("failed");
        match status {
            "success" => {
                output.extend(parse_child_items(run_id, child.get("output"))?);
            }
            "failed" => return Err(child_failure(run_id, child.get("error"))),
            "cancelled" => {
                return Err(NodeError::new(
                    "child_cancelled",
                    format!("The called workflow's run {run_id} was cancelled."),
                )
                .with_details(json!({ "run_id": run_id })));
            }
            other => {
                return Err(NodeError::new(
                    "invalid_child_result",
                    format!("The called workflow's run {run_id} ended with status {other:?}."),
                ));
            }
        }
    }
    Ok(main_output(output))
}

#[async_trait]
impl Node for RunWorkflowNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let Some(object) = params.as_object() else {
            return issues;
        };
        match object.get("workflow") {
            None | Some(Value::Null) => {
                issues.push(ParamIssue::new("workflow", "Choose a workflow to run."));
            }
            Some(Value::String(text)) => {
                let trimmed = text.trim();
                if trimmed.is_empty()
                    || (!trimmed.contains("{{") && trimmed.parse::<WorkflowId>().is_err())
                {
                    issues.push(ParamIssue::new("workflow", "Choose a workflow to run."));
                }
            }
            Some(_) => issues.push(ParamIssue::new(
                "workflow",
                "The workflow must be a workflow ID.",
            )),
        }
        match object.get("mode") {
            None | Some(Value::Null) => {}
            Some(Value::String(mode)) if mode == MODE_ALL || mode == MODE_EACH => {}
            Some(_) => issues.push(ParamIssue::new(
                "mode",
                "Choose \"all\" to run once for all items or \"each\" to run once for each item.",
            )),
        }
        match object.get("wait") {
            None | Some(Value::Null) | Some(Value::Bool(_)) => {}
            Some(_) => issues.push(ParamIssue::new(
                "wait",
                "Wait for completion must be true or false.",
            )),
        }
        match object.get("concurrency") {
            None | Some(Value::Null) => {}
            Some(Value::Number(number)) => {
                if number
                    .as_u64()
                    .is_none_or(|value| value == 0 || value > MAX_CONCURRENCY)
                {
                    issues.push(ParamIssue::new(
                        "concurrency",
                        format!("Concurrency must be a whole number from 1 to {MAX_CONCURRENCY}."),
                    ));
                }
            }
            Some(_) => issues.push(ParamIssue::new(
                "concurrency",
                format!("Concurrency must be a whole number from 1 to {MAX_CONCURRENCY}."),
            )),
        }
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![MAIN_PORT.to_owned()]
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        mut input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        if ctx.cancelled().is_cancelled() {
            return Err(NodeError::new("cancelled", "The step was cancelled."));
        }
        let items = input.remove(MAIN_PORT).unwrap_or_default();
        if items.is_empty() {
            return Ok(main_output(Vec::new()));
        }
        let first = ctx.params(0).await?;
        let first_params = as_object(first)?;
        let settings = Settings::from_params(&first_params)?;

        match settings.mode {
            Mode::All => {
                let workflow_id = workflow_from_params(&first_params)?;
                let child = ctx.run_workflow(workflow_id, items, settings.wait).await?;
                let result = classify(child);
                if settings.wait && matches!(result, CallResult::Waiting(_)) {
                    return Ok(NodeOutcome::Suspend(suspend_request(1)));
                }
                Ok(continue_output(vec![result]))
            }
            Mode::Each => {
                let count = items.len();
                let items = Arc::new(items);
                let first_params = Arc::new(first_params);
                let prepare = |index: usize| {
                    let items = Arc::clone(&items);
                    let first_params = Arc::clone(&first_params);
                    async move {
                        let params = if index == 0 {
                            (*first_params).clone()
                        } else {
                            as_object(ctx.params(index).await?)?
                        };
                        let workflow_id = workflow_from_params(&params)?;
                        let Some(item) = items.get(index).cloned() else {
                            return Err(NodeError::new(
                                "invalid_params",
                                "The input items changed while the step was running.",
                            ));
                        };
                        Ok::<(WorkflowId, Item), NodeError>((workflow_id, item))
                    }
                };
                if settings.wait {
                    // Start children in input order so the engine records their IDs in
                    // that order and resumed results keep the input order.
                    let prepared = stream::iter(0..count)
                        .map(prepare)
                        .buffered(settings.concurrency)
                        .try_collect::<Vec<_>>()
                        .await?;
                    let mut results = Vec::with_capacity(prepared.len());
                    for (workflow_id, item) in prepared {
                        if ctx.cancelled().is_cancelled() {
                            return Err(NodeError::new("cancelled", "The step was cancelled."));
                        }
                        let child = ctx.run_workflow(workflow_id, vec![item], true).await?;
                        results.push(classify(child));
                    }
                    let waiting = waiting_count(&results);
                    if waiting > 0 {
                        return Ok(NodeOutcome::Suspend(suspend_request(waiting)));
                    }
                    Ok(continue_output(results))
                } else {
                    let results = stream::iter(0..count)
                        .map(|index| {
                            let prepare = prepare(index);
                            async move {
                                let (workflow_id, item) = prepare.await?;
                                let child =
                                    ctx.run_workflow(workflow_id, vec![item], false).await?;
                                Ok::<CallResult, NodeError>(classify(child))
                            }
                        })
                        .buffered(settings.concurrency)
                        .try_collect::<Vec<_>>()
                        .await?;
                    Ok(continue_output(results))
                }
            }
        }
    }

    async fn resume(
        &self,
        ctx: &dyn NodeContext,
        _input: PortMap,
        data: ResumeData,
    ) -> Result<NodeOutcome, NodeError> {
        if ctx.cancelled().is_cancelled() {
            return Err(NodeError::new("cancelled", "The step was cancelled."));
        }
        match data {
            ResumeData::ChildFinished(value) => results_from_children(&value),
            ResumeData::Timer | ResumeData::TimedOut | ResumeData::Submitted(_) => {
                Err(NodeError::new(
                    "unexpected_resume",
                    "The Run workflow step can only continue when its called workflows finish.",
                ))
            }
        }
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(RunWorkflowNode::new());
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use ironpipe_core::{
        Item, NodeOutcome, NodeSpec, PortMap, ResumeData, RunId, SuspendKind, WorkflowId,
        testkit::FakeContext,
    };
    use serde_json::json;

    use super::*;

    fn node() -> RunWorkflowNode {
        RunWorkflowNode::new()
    }

    fn item(value: Value) -> Item {
        Item::new(value.as_object().unwrap().clone())
    }

    fn field<'a>(descriptor: &'a NodeDescriptor, key: &str) -> &'a ParamField {
        descriptor
            .params
            .iter()
            .find(|field| field.key == key)
            .unwrap_or_else(|| panic!("missing field {key}"))
    }

    fn main_input(items: Vec<Item>) -> PortMap {
        PortMap::from([(MAIN_PORT.to_owned(), items)])
    }

    #[test]
    fn descriptor_and_defaults() {
        let node = node();
        let descriptor = node.descriptor();
        assert_eq!(descriptor.node_type, "action.run_workflow");
        assert_eq!(descriptor.name, "Run workflow");
        assert_eq!(descriptor.group, NodeGroup::Action);
        assert_eq!(descriptor.inputs, vec![MAIN_PORT]);
        assert!(!descriptor.safe_to_repeat);
        assert_eq!(field(descriptor, "workflow").kind, ParamKind::Workflow);
        assert!(field(descriptor, "workflow").required);
        assert!(field(descriptor, "workflow").expressions);
        assert_eq!(field(descriptor, "mode").default, json!("all"));
        assert_eq!(field(descriptor, "wait").default, json!(true));
        assert_eq!(field(descriptor, "concurrency").default, json!(4));
        assert_eq!(
            field(descriptor, "concurrency")
                .show_when
                .as_ref()
                .unwrap()
                .equals,
            vec![json!("each")]
        );
    }

    #[test]
    fn validation_reports_bad_parameters() {
        let node = node();
        let workflow_id = WorkflowId::new().to_string();
        assert!(
            node.validate(&json!({
                "workflow": workflow_id,
                "mode": "all",
                "wait": true,
                "concurrency": 4,
            }))
            .is_empty()
        );
        assert!(
            node.validate(&json!({ "workflow": "{{ $json.target }}" }))
                .is_empty()
        );
        let issues = node.validate(&json!({
            "workflow": "not-a-workflow",
            "mode": "some",
            "wait": "yes",
            "concurrency": 0,
        }));
        let paths: Vec<&str> = issues.iter().map(|issue| issue.path.as_str()).collect();
        for expected in ["workflow", "mode", "wait", "concurrency"] {
            assert!(paths.contains(&expected), "missing {expected}: {paths:?}");
        }
        assert!(
            !node
                .validate(&json!({ "workflow": WorkflowId::new().to_string(), "concurrency": 17 }))
                .is_empty()
        );
    }

    #[tokio::test]
    async fn mode_all_waits_and_resumes_with_child_output() {
        let node = node();
        let workflow_id = WorkflowId::new();
        let child_id = RunId::new();
        let items = vec![item(json!({ "a": 1 })), item(json!({ "b": 2 }))];
        let spec = NodeSpec::new("call", "action.run_workflow").with_params(json!({
            "workflow": workflow_id.to_string(),
            "mode": "all",
            "wait": true,
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .child_result(ChildRun::Waiting(child_id))
            .build();
        let outcome = node.execute(&ctx, main_input(items.clone())).await.unwrap();
        let NodeOutcome::Suspend(request) = outcome else {
            panic!("expected suspend");
        };
        assert_eq!(request.kind, SuspendKind::ChildRun);
        assert_eq!(request.wake_at, None);
        assert_eq!(request.page, json!({ "child_runs": 1 }));
        let calls = ctx.child_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].workflow_id, workflow_id);
        assert_eq!(calls[0].items, items);
        assert!(calls[0].wait);

        let payload = json!({
            "children": [{
                "run_id": child_id.to_string(),
                "status": "success",
                "output": [{ "answer": 42 }],
                "error": null,
            }]
        });
        let outcome = node
            .resume(&ctx, main_input(items), ResumeData::ChildFinished(payload))
            .await
            .unwrap();
        assert_eq!(
            outcome,
            NodeOutcome::Output(PortMap::from([(
                MAIN_PORT.to_owned(),
                vec![item(json!({ "answer": 42 }))]
            )]))
        );
    }

    #[tokio::test]
    async fn mode_each_starts_one_child_per_item_in_input_order() {
        let node = node();
        let workflow_id = WorkflowId::new();
        let items = vec![
            item(json!({ "id": 0 })),
            item(json!({ "id": 1 })),
            item(json!({ "id": 2 })),
        ];
        let child_ids: Vec<RunId> = (0..3).map(|_| RunId::new()).collect();
        let spec = NodeSpec::new("call", "action.run_workflow").with_params(json!({
            "workflow": workflow_id.to_string(),
            "mode": "each",
            "wait": true,
            "concurrency": 2,
        }));
        let mut builder = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items.clone());
        for id in &child_ids {
            builder = builder.child_result(ChildRun::Waiting(*id));
        }
        let ctx = builder.build();
        let outcome = node.execute(&ctx, main_input(items.clone())).await.unwrap();
        assert!(matches!(
            outcome,
            NodeOutcome::Suspend(request) if request.kind == SuspendKind::ChildRun
        ));
        let calls = ctx.child_calls();
        assert_eq!(calls.len(), 3);
        for (index, call) in calls.iter().enumerate() {
            assert_eq!(call.workflow_id, workflow_id);
            assert_eq!(call.items, vec![items[index].clone()]);
            assert!(call.wait);
        }
        let children: Vec<Value> = child_ids
            .iter()
            .enumerate()
            .map(|(index, id)| {
                json!({
                    "run_id": id.to_string(),
                    "status": "success",
                    "output": [{ "id": index }],
                    "error": null,
                })
            })
            .collect();
        let outcome = node
            .resume(
                &ctx,
                main_input(items),
                ResumeData::ChildFinished(json!({ "children": children })),
            )
            .await
            .unwrap();
        assert_eq!(
            outcome,
            NodeOutcome::Output(PortMap::from([(
                MAIN_PORT.to_owned(),
                vec![
                    item(json!({ "id": 0 })),
                    item(json!({ "id": 1 })),
                    item(json!({ "id": 2 })),
                ]
            )]))
        );
    }

    #[tokio::test]
    async fn per_item_workflow_expression_resolves_for_each_item() {
        let node = node();
        let first = WorkflowId::new();
        let second = WorkflowId::new();
        let items = vec![
            item(json!({ "target": first.to_string() })),
            item(json!({ "target": second.to_string() })),
        ];
        let spec = NodeSpec::new("call", "action.run_workflow").with_params(json!({
            "workflow": "{{ $json.target }}",
            "mode": "each",
            "wait": false,
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .child_result(ChildRun::Started(RunId::new()))
            .child_result(ChildRun::Started(RunId::new()))
            .build();
        let outcome = node.execute(&ctx, main_input(items)).await.unwrap();
        let calls = ctx.child_calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].workflow_id, first);
        assert_eq!(calls[1].workflow_id, second);
        assert!(!calls[0].wait);
        let NodeOutcome::Output(ports) = outcome else {
            panic!("expected output");
        };
        assert_eq!(ports[MAIN_PORT].len(), 2);
        assert!(ports[MAIN_PORT][0].json.contains_key("run_id"));
    }

    #[tokio::test]
    async fn continuing_without_waiting_returns_started_run_ids() {
        let node = node();
        let workflow_id = WorkflowId::new();
        let child_id = RunId::new();
        let items = vec![item(json!({ "x": 1 }))];
        let spec = NodeSpec::new("call", "action.run_workflow").with_params(json!({
            "workflow": workflow_id.to_string(),
            "wait": false,
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .items(items.clone())
            .child_result(ChildRun::Started(child_id))
            .build();
        let outcome = node.execute(&ctx, main_input(items)).await.unwrap();
        assert_eq!(
            outcome,
            NodeOutcome::Output(PortMap::from([(
                MAIN_PORT.to_owned(),
                vec![item(json!({ "run_id": child_id.to_string() }))]
            )]))
        );
        let calls = ctx.child_calls();
        assert_eq!(calls.len(), 1);
        assert!(!calls[0].wait);
    }

    #[tokio::test]
    async fn failed_child_names_run_and_step() {
        let node = node();
        let child_id = RunId::new();
        let spec = NodeSpec::new("call", "action.run_workflow").with_params(json!({
            "workflow": WorkflowId::new().to_string(),
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .build();
        let payload = json!({
            "children": [{
                "run_id": child_id.to_string(),
                "status": "failed",
                "output": [],
                "error": {
                    "code": "child_boom",
                    "message": "Child exploded.",
                    "node_id": "explode",
                }
            }]
        });
        let error = node
            .resume(&ctx, PortMap::new(), ResumeData::ChildFinished(payload))
            .await
            .unwrap_err();
        assert_eq!(error.code, "child_failed");
        assert!(
            error.message.contains(&child_id.to_string()),
            "{}",
            error.message
        );
        assert!(error.message.contains("explode"), "{}", error.message);
        assert!(
            error.message.contains("Child exploded."),
            "{}",
            error.message
        );
        let details = error.details.as_ref().unwrap();
        assert_eq!(details["run_id"], json!(child_id.to_string()));
        assert_eq!(details["node_id"], json!("explode"));
    }

    #[tokio::test]
    async fn cancelled_child_names_run() {
        let node = node();
        let child_id = RunId::new();
        let spec = NodeSpec::new("call", "action.run_workflow");
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .build();
        let payload = json!({
            "children": [{
                "run_id": child_id.to_string(),
                "status": "cancelled",
                "output": [],
                "error": null,
            }]
        });
        let error = node
            .resume(&ctx, PortMap::new(), ResumeData::ChildFinished(payload))
            .await
            .unwrap_err();
        assert_eq!(error.code, "child_cancelled");
        assert!(error.message.contains(&child_id.to_string()));
    }

    #[tokio::test]
    async fn empty_input_produces_no_calls() {
        let node = node();
        let spec = NodeSpec::new("call", "action.run_workflow").with_params(json!({
            "workflow": WorkflowId::new().to_string(),
        }));
        let ctx = FakeContext::builder(spec)
            .descriptor(node.descriptor())
            .build();
        let outcome = node.execute(&ctx, PortMap::new()).await.unwrap();
        assert_eq!(
            outcome,
            NodeOutcome::Output(PortMap::from([(MAIN_PORT.to_owned(), Vec::new())]))
        );
        assert!(ctx.child_calls().is_empty());
    }
}
