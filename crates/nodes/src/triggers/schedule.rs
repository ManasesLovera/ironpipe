//! The `trigger.schedule` step.

use std::sync::LazyLock;

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome, NodeRegistry,
    ParamField, ParamIssue, ParamKind, PortMap, async_trait,
};
use serde_json::{Value, json};

use super::{pass_through, select_kind, validate_select};

const MODES: &[&str] = &["interval", "cron"];
const MISSED_RUN_POLICIES: &[&str] = &["skip", "run_latest"];

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| NodeDescriptor {
    node_type: "trigger.schedule",
    version: 1,
    name: "Schedule trigger",
    description: "Starts a workflow on an interval or cron schedule.",
    group: NodeGroup::Trigger,
    icon: "clock",
    inputs: Vec::new(),
    params: vec![
        ParamField::new(
            "mode",
            "Schedule type",
            select_kind(&[("interval", "Interval"), ("cron", "Cron expression")]),
        )
        .default_value("interval"),
        ParamField::new("interval", "Interval", ParamKind::Duration)
            .required()
            .default_value(3_600_000_u64)
            .help("How often to run, stored in whole milliseconds.")
            .show_when("mode", vec![json!("interval")]),
        ParamField::new("cron", "Cron expression", ParamKind::Cron)
            .required()
            .help("Five-field cron expression evaluated in the workflow timezone.")
            .show_when("mode", vec![json!("cron")]),
        ParamField::new(
            "missed_run",
            "If a run is missed",
            select_kind(&[
                ("skip", "Skip missed runs"),
                ("run_latest", "Run latest missed"),
            ]),
        )
        .default_value("skip"),
        ParamField::new(
            "skip_if_active",
            "Skip if previous run is still active",
            ParamKind::Boolean,
        )
        .default_value(false),
    ],
    safe_to_repeat: true,
});

struct ScheduleTrigger;

#[async_trait]
impl Node for ScheduleTrigger {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        if let Some(issue) = validate_select(params, "mode", MODES) {
            issues.push(issue);
        }
        if let Some(issue) = validate_select(params, "missed_run", MISSED_RUN_POLICIES) {
            issues.push(issue);
        }
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("interval");
        match mode {
            "interval" => {
                if let Some(val) = params.get("interval") {
                    match val.as_u64() {
                        Some(ms) if ms > 0 => {}
                        _ => issues.push(ParamIssue::new(
                            "interval",
                            "Interval must be a positive whole number of milliseconds.",
                        )),
                    }
                }
            }
            "cron" => {
                if let Some(cron) = params.get("cron").and_then(Value::as_str)
                    && !cron.trim().is_empty()
                    && cron.split_whitespace().count() != 5
                {
                    issues.push(ParamIssue::new(
                        "cron",
                        "Use a five-field cron expression (minute, hour, day, month, weekday).",
                    ));
                }
            }
            _ => {}
        }
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![MAIN_PORT.to_owned()]
    }

    async fn execute(
        &self,
        _ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        pass_through(input)
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(ScheduleTrigger);
}
