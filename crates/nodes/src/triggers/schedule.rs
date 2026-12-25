//! The `trigger.schedule` step.

use ironpipe_core::{
    Node, NodeContext, NodeDescriptor, NodeError, NodeOutcome, NodeRegistry, ParamField,
    ParamIssue, ParamKind, PortMap, SelectOption, async_trait,
};
use serde_json::{Value, json};

use super::{check_bool, check_choice, passthrough, trigger_descriptor};

const MODES: &[&str] = &["interval", "cron"];
const MISSED_RUNS: &[&str] = &["skip", "latest"];

struct ScheduleNode {
    descriptor: NodeDescriptor,
}

impl ScheduleNode {
    fn new() -> Self {
        Self {
            descriptor: trigger_descriptor(
                "trigger.schedule",
                "Schedule",
                "Start a run on a repeating interval or a cron schedule.",
                "clock",
                vec![
                    ParamField::new(
                        "mode",
                        "Schedule type",
                        ParamKind::Select(vec![
                            SelectOption {
                                value: "interval",
                                label: "Interval",
                            },
                            SelectOption {
                                value: "cron",
                                label: "Cron",
                            },
                        ]),
                    )
                    .default_value("interval")
                    .help("Run every fixed time interval, or at times described by a cron expression."),
                    ParamField::new("interval", "Interval", ParamKind::Duration)
                        .required()
                        .default_value(3_600_000)
                        .help("Time between runs. For example, 3600000 milliseconds is one hour.")
                        .show_when("mode", vec![json!("interval")]),
                    ParamField::new("cron", "Cron expression", ParamKind::Cron)
                        .required()
                        .help(
                            "Five fields: minute hour day month weekday, in the workflow \
                             time zone. For example, 0 9 * * 1 runs at 09:00 on Mondays.",
                        )
                        .show_when("mode", vec![json!("cron")]),
                    ParamField::new(
                        "missed_runs",
                        "Missed runs",
                        ParamKind::Select(vec![
                            SelectOption {
                                value: "skip",
                                label: "Skip them",
                            },
                            SelectOption {
                                value: "latest",
                                label: "Run the latest missed one",
                            },
                        ]),
                    )
                    .default_value("skip")
                    .help(
                        "What to do with runs missed while the server was stopped. Skip \
                         them, or run the latest missed time once when it starts again.",
                    ),
                    ParamField::new("skip_if_running", "Skip while running", ParamKind::Boolean)
                        .default_value(false)
                        .help("Do not start a new run while the previous run of this workflow is still active."),
                ],
            ),
        }
    }
}

fn valid_cron(text: &str) -> bool {
    let fields: Vec<&str> = text.split_whitespace().collect();
    fields.len() == 5
        && fields.iter().all(|field| {
            !field.is_empty()
                && field
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '*' | '/' | ',' | '-' | '?'))
        })
}

#[async_trait]
impl Node for ScheduleNode {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        check_choice(params, "mode", MODES, &mut issues);
        check_choice(params, "missed_runs", MISSED_RUNS, &mut issues);
        check_bool(params, "skip_if_running", &mut issues);
        let mode = params
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("interval");
        if mode == "interval" {
            match params.get("interval") {
                None | Some(Value::Null) => {}
                Some(Value::Number(number)) => {
                    if number.as_u64().is_none_or(|ms| ms == 0) {
                        issues.push(ParamIssue::new(
                            "interval",
                            "Enter a whole number of milliseconds longer than zero.",
                        ));
                    }
                }
                Some(Value::String(text)) if text.trim().is_empty() => {
                    // The core validator reports blank required fields.
                }
                Some(_) => issues.push(ParamIssue::new(
                    "interval",
                    "Enter a whole number of milliseconds longer than zero.",
                )),
            }
        } else if mode == "cron" {
            match params.get("cron") {
                None | Some(Value::Null) => {}
                Some(Value::String(text)) => {
                    if !text.trim().is_empty() && !valid_cron(text) {
                        issues.push(ParamIssue::new(
                            "cron",
                            "Use five fields: minute hour day month weekday, such as \
                             0 9 * * 1.",
                        ));
                    }
                }
                Some(_) => issues.push(ParamIssue::new(
                    "cron",
                    "The cron expression must be text, such as 0 9 * * 1.",
                )),
            }
        }
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec!["main".into()]
    }

    async fn execute(
        &self,
        _ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        passthrough(input)
    }
}

/// Adds this step to the registry.
pub(crate) fn register(registry: &mut NodeRegistry) {
    registry.register(ScheduleNode::new());
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, NodeSpec, testkit::FakeContext};
    use serde_json::{Value, json};

    use super::*;

    fn node() -> ScheduleNode {
        ScheduleNode::new()
    }

    #[tokio::test]
    async fn passes_start_items_through() {
        let node = node();
        let item = Item::new(match json!({"scheduled_at": "2026-01-01T09:00:00Z"}) {
            Value::Object(map) => map,
            _ => panic!("object"),
        });
        let params = json!({
            "mode": "cron",
            "cron": "0 9 * * 1",
            "missed_runs": "latest",
            "skip_if_running": true
        });
        let ctx =
            FakeContext::builder(NodeSpec::new("daily", "trigger.schedule").with_params(params))
                .descriptor(node.descriptor())
                .items(vec![item.clone()])
                .build();
        let mut input = PortMap::new();
        input.insert("main".into(), vec![item.clone()]);
        let NodeOutcome::Output(out) = node.execute(&ctx, input).await.expect("run") else {
            panic!("trigger does not suspend");
        };
        assert_eq!(out["main"], [item]);
        let NodeOutcome::Output(out) = node
            .execute(
                &FakeContext::builder(NodeSpec::new("daily", "trigger.schedule"))
                    .descriptor(node.descriptor())
                    .build(),
                PortMap::new(),
            )
            .await
            .expect("run")
        else {
            panic!("trigger does not suspend");
        };
        assert!(out["main"].is_empty());
    }

    #[test]
    fn validates_interval_and_cron() {
        let node = node();
        assert!(
            node.validate(&json!({"mode": "interval", "interval": 60_000}))
                .is_empty()
        );
        assert!(
            node.validate(&json!({"mode": "cron", "cron": "0 9 * * 1"}))
                .is_empty()
        );
        let issues = node.validate(&json!({
            "mode": "interval",
            "interval": 0,
            "missed_runs": "never",
            "skip_if_running": "yes"
        }));
        let paths: Vec<_> = issues.iter().map(|i| i.path.as_str()).collect();
        assert!(paths.contains(&"interval"));
        assert!(paths.contains(&"missed_runs"));
        assert!(paths.contains(&"skip_if_running"));
        let issues = node.validate(&json!({"mode": "cron", "cron": "0 9 * *"}));
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].path, "cron");
        let issues = node.validate(&json!({"mode": "cron", "cron": 5}));
        assert_eq!(issues[0].path, "cron");
        let issues = node.validate(&json!({"mode": "hourly"}));
        assert_eq!(issues[0].path, "mode");
        assert!(
            node.validate(&json!({"interval": -5}))
                .iter()
                .any(|i| i.path == "interval")
        );
        assert_eq!(node.outputs(&json!({})), ["main"]);
        let mut registry = NodeRegistry::new();
        register(&mut registry);
    }
}
