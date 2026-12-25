//! The `trigger.schedule` step.

use ironpipe_core::{
    MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use super::{pass_through, trigger_descriptor};

struct ScheduleTrigger {
    descriptor: NodeDescriptor,
}

impl ScheduleTrigger {
    fn new() -> Self {
        let mode = ParamField::new(
            "mode",
            "Schedule type",
            ParamKind::Select(vec![
                SelectOption {
                    value: "interval",
                    label: "Interval",
                },
                SelectOption {
                    value: "cron",
                    label: "Cron expression",
                },
            ]),
        )
        .required()
        .default_value("interval");

        let interval = ParamField::new("interval", "Interval", ParamKind::Duration)
            .required()
            .default_value(3_600_000)
            .help("Time between runs, in milliseconds.")
            .show_when("mode", vec![json!("interval")]);

        let cron = ParamField::new("cron", "Cron expression", ParamKind::Cron)
            .required()
            .help("Five-field cron expression in the workflow timezone.")
            .show_when("mode", vec![json!("cron")]);

        let missed_run_policy = ParamField::new(
            "missed_run_policy",
            "Missed-run policy",
            ParamKind::Select(vec![
                SelectOption {
                    value: "skip",
                    label: "Skip missed runs",
                },
                SelectOption {
                    value: "run_latest",
                    label: "Run latest missed run",
                },
            ]),
        )
        .required()
        .default_value("skip");

        let skip_if_running = ParamField::new(
            "skip_if_running",
            "Skip if still running",
            ParamKind::Boolean,
        )
        .default_value(false)
        .help("Skip a scheduled run if the previous run is still active.");

        Self {
            descriptor: trigger_descriptor(
                "trigger.schedule",
                "Schedule",
                "Starts a workflow on an interval or cron schedule.",
                "clock",
                vec![mode, interval, cron, missed_run_policy, skip_if_running],
            ),
        }
    }
}

#[async_trait]
impl Node for ScheduleTrigger {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("interval");
        match mode {
            "interval" => {
                if let Some(value) = params.get("interval") {
                    match value.as_i64() {
                        Some(ms) if ms > 0 => {}
                        _ => issues.push(ParamIssue::new(
                            "interval",
                            "Enter a positive number of milliseconds.",
                        )),
                    }
                }
            }
            "cron" => {
                if let Some(expr) = params.get("cron").and_then(Value::as_str) {
                    let count = expr.split_whitespace().count();
                    if count != 0 && count != 5 {
                        issues.push(ParamIssue::new(
                            "cron",
                            "Use a five-field cron expression, such as \"0 9 * * 1-5\".",
                        ));
                    }
                }
            }
            other => issues.push(ParamIssue::new(
                "mode",
                format!("Unknown schedule mode {other:?}. Use \"interval\" or \"cron\"."),
            )),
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
        Ok(pass_through(input))
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(ScheduleTrigger::new());
}
