//! Each validation rule, passing and failing.
#![cfg(feature = "testkit")]

use ironpipe_core::{
    Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry, NodeSpec,
    OnError, ParamField, ParamIssue, ParamKind, PortMap, ValidationReport, Workflow, async_trait,
    testkit::{StubNode, WorkflowBuilder},
    validate,
};
use serde_json::{Value, json};

/// A step with its own parameter rule.
struct Picky(StubNode);

#[async_trait]
impl Node for Picky {
    fn descriptor(&self) -> &NodeDescriptor {
        self.0.descriptor()
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        if params["bad"] == true {
            vec![
                ParamIssue::new("bad", "Turn it off."),
                ParamIssue::new("", "No."),
            ]
        } else {
            Vec::new()
        }
    }

    fn outputs(&self, params: &Value) -> Vec<String> {
        self.0.outputs(params)
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        self.0.execute(ctx, input).await
    }
}

fn registry() -> NodeRegistry {
    let mut registry = NodeRegistry::new();
    registry.register(StubNode::new("start", NodeGroup::Trigger));
    registry.register(StubNode::new("step", NodeGroup::Logic));
    registry.register(Picky(StubNode::new("picky", NodeGroup::Logic)));
    registry.register(
        StubNode::new("form", NodeGroup::Action)
            .param(ParamField::new("url", "URL", ParamKind::Text).required())
            .param(
                ParamField::new("mode", "Mode", ParamKind::Text)
                    .required()
                    .default_value("plain"),
            )
            .param(
                ParamField::new("token", "Token", ParamKind::Text)
                    .required()
                    .show_when("mode", vec![json!("secure")]),
            )
            .param(ParamField::new(
                "rows",
                "Rows",
                ParamKind::List(vec![
                    ParamField::new("name", "Name", ParamKind::Text).required(),
                ]),
            )),
    );
    registry
}

/// `start -> a`, where `a` is the given step.
fn flow(a: NodeSpec) -> Workflow {
    WorkflowBuilder::new("Test")
        .node("start", "start")
        .spec(a)
        .edge("start", "a")
        .build()
}

fn plain() -> Workflow {
    flow(NodeSpec::new("a", "step"))
}

fn check(workflow: &Workflow) -> ValidationReport {
    validate(workflow, &registry())
}

#[track_caller]
fn passes(workflow: &Workflow) {
    let report = check(workflow);
    assert!(report.errors.is_empty(), "{report:?}");
}

#[track_caller]
fn fails(workflow: &Workflow, path: &str) {
    let report = check(workflow);
    let paths: Vec<&str> = report.errors.iter().map(|i| i.path.as_str()).collect();
    assert_eq!(paths, [path], "{report:?}");
}

#[test]
fn format_name_and_timezone() {
    let mut workflow = plain();
    workflow.settings.timezone = "America/Santo_Domingo".into();
    passes(&workflow);

    workflow.format = 2;
    fails(&workflow, "format");
    workflow = plain();
    workflow.name = "  ".into();
    fails(&workflow, "name");
    workflow = plain();
    workflow.settings.timezone = "Mars/Olympus".into();
    fails(&workflow, "settings.timezone");
}

#[test]
fn step_ids() {
    let max = format!("a{}", "_1".repeat(31) + "z");
    assert_eq!(max.len(), 64);
    for good in ["b", "b_2", &max] {
        let mut workflow = plain();
        workflow.nodes[1].id = good.into();
        workflow.edges[0].to = good.into();
        passes(&workflow);
    }
    let long = "a".repeat(65);
    for bad in ["", "A", "1a", "_a", "a-b", "é", &long] {
        let mut workflow = plain();
        workflow.nodes[1].id = bad.into();
        workflow.edges[0].to = bad.into();
        fails(&workflow, "nodes[1].id");
    }
    let mut workflow = plain();
    workflow.nodes.push(NodeSpec::new("a", "step"));
    fails(&workflow, "nodes[2].id");
}

#[test]
fn known_types_and_versions() {
    passes(&plain());
    fails(&flow(NodeSpec::new("a", "nope")), "nodes[1].type");
    let mut spec = NodeSpec::new("a", "step");
    spec.type_version = 2;
    fails(&flow(spec), "nodes[1].type");
}

#[test]
fn edge_ends_and_ports() {
    let mut workflow = plain();
    workflow.edges[0].from = "gone".into();
    fails(&workflow, "edges[0].from");
    workflow = plain();
    workflow.edges[0].to = "gone".into();
    fails(&workflow, "edges[0].to");
    workflow = plain();
    workflow.edges[0].output = "other".into();
    fails(&workflow, "edges[0].output");
    workflow = plain();
    workflow.edges[0].input = "other".into();
    fails(&workflow, "edges[0].input");
    workflow = plain();
    workflow.edges.push(workflow.edges[0].clone());
    fails(&workflow, "edges[1]");
}

#[test]
fn the_error_output_needs_the_setting() {
    let mut workflow = plain();
    workflow.nodes.push(NodeSpec::new("b", "step"));
    workflow = WorkflowBuilder::new("Test")
        .node("start", "start")
        .spec(workflow.nodes[1].clone())
        .node("b", "step")
        .edge("start", "a")
        .connect("a", "error", "b", "main")
        .build();
    fails(&workflow, "edges[1].output");
    workflow.nodes[1].on_error = OnError::ErrorOutput;
    passes(&workflow);
}

#[test]
fn no_cycles() {
    let mut workflow = WorkflowBuilder::new("Test")
        .node("start", "start")
        .node("a", "step")
        .node("b", "step")
        .node("c", "step")
        .node("d", "step")
        .edge("start", "a")
        .edge("a", "b")
        .edge("a", "c")
        .edge("b", "d")
        .edge("c", "d")
        .build();
    passes(&workflow); // A diamond is not a loop.
    workflow.edges.push(ironpipe_core::Edge {
        from: "c".into(),
        output: "main".into(),
        to: "a".into(),
        input: "main".into(),
    });
    fails(&workflow, "edges");
    let message = &check(&workflow).errors[0].message;
    assert!(message.contains("through: a, c."), "{message}");

    let itself = WorkflowBuilder::new("Test")
        .node("start", "start")
        .node("a", "step")
        .edge("start", "a")
        .edge("a", "a")
        .build();
    fails(&itself, "edges");
}

#[test]
fn long_chains_do_not_overflow() {
    let mut builder = WorkflowBuilder::new("Test").node("n0", "start");
    for i in 1..20_000 {
        builder = builder
            .node(&format!("n{i}"), "step")
            .edge(&format!("n{}", i - 1), &format!("n{i}"));
    }
    passes(&builder.build());
}

#[test]
fn trigger_rules() {
    let two = WorkflowBuilder::new("Test")
        .node("start", "start")
        .node("other", "start")
        .node("a", "step")
        .edge("start", "a")
        .edge("other", "a")
        .build();
    passes(&two);

    let mut into_trigger = two.clone();
    into_trigger.edges[1] = ironpipe_core::Edge {
        from: "a".into(),
        output: "main".into(),
        to: "other".into(),
        input: "main".into(),
    };
    fails(&into_trigger, "edges[1].to");

    let none = WorkflowBuilder::new("Test").node("a", "step").build();
    fails(&none, "nodes");
}

#[test]
fn unreached_steps_are_warnings() {
    assert!(check(&plain()).warnings.is_empty());
    let mut workflow = plain();
    workflow.nodes.push(NodeSpec::new("lost", "step"));
    let report = check(&workflow);
    assert!(report.is_ok());
    assert_eq!(report.warnings.len(), 1);
    assert_eq!(report.warnings[0].node_id.as_deref(), Some("lost"));
}

#[test]
fn required_parameters() {
    let form = |params| flow(NodeSpec::new("a", "form").with_params(params));
    passes(&form(json!({ "url": "x" })));
    passes(&form(json!({ "url": "x", "mode": "secure", "token": "t" })));
    passes(&form(json!({ "url": "x", "rows": [{ "name": "n" }] })));
    for params in [json!({}), json!({ "url": null }), json!({ "url": " " })] {
        fails(&form(params), "nodes[1].params.url");
    }
    fails(
        &form(json!({ "url": "x", "mode": "" })),
        "nodes[1].params.mode",
    );
    fails(
        &form(json!({ "url": "x", "mode": "secure" })),
        "nodes[1].params.token",
    );
    fails(
        &form(json!({ "url": "x", "rows": [{}] })),
        "nodes[1].params.rows[0].name",
    );
    fails(
        &form(json!({ "url": "x", "rows": [1] })),
        "nodes[1].params.rows[0]",
    );
    fails(&form(json!([])), "nodes[1].params");
}

#[test]
fn step_specific_rules() {
    passes(&flow(NodeSpec::new("a", "picky")));
    let report = check(&flow(
        NodeSpec::new("a", "picky").with_params(json!({ "bad": true })),
    ));
    let paths: Vec<&str> = report.errors.iter().map(|i| i.path.as_str()).collect();
    assert_eq!(paths, ["nodes[1].params.bad", "nodes[1].params"]);
}

#[test]
fn retry_limits() {
    for (attempts, ok) in [(0, false), (1, true), (10, true), (11, false)] {
        let mut spec = NodeSpec::new("a", "step");
        spec.retry.max_attempts = attempts;
        if ok {
            passes(&flow(spec));
        } else {
            fails(&flow(spec), "nodes[1].retry.max_attempts");
        }
    }
}

#[test]
fn all_problems_are_reported_at_once() {
    let mut workflow = flow(NodeSpec::new("a", "form"));
    workflow.name.clear();
    workflow.settings.timezone.clear();
    workflow.edges[0].output = "x".into();
    assert_eq!(check(&workflow).errors.len(), 4);
}
