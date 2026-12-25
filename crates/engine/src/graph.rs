//! Run plan built from a workflow graph.
//!
//! A plan holds only the steps that take part in one run and the edges between them.
//! Which steps those are depends on the trigger, on the optional target step, and on
//! the outputs that are reused instead of being computed again.

use std::collections::{BTreeMap, HashMap};

use ironpipe_core::{PortMap, Workflow};

/// Why a plan cannot be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlanError {
    /// The trigger step is not in the workflow.
    UnknownTrigger(String),
    /// The target step is not in the workflow.
    UnknownTarget(String),
    /// The trigger does not lead to the target step.
    TargetUnreachable(String),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownTrigger(id) => write!(f, "The trigger step {id} does not exist."),
            Self::UnknownTarget(id) => write!(f, "The target step {id} does not exist."),
            Self::TargetUnreachable(id) => {
                write!(
                    f,
                    "The step {id} cannot be reached from the chosen trigger."
                )
            }
        }
    }
}

/// An edge that takes part in the run, seen from its target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlanEdge {
    /// Plan index of the source.
    pub(crate) from: usize,
    /// Output of the source.
    pub(crate) output: String,
    /// Input of the target.
    pub(crate) input: String,
}

/// A step that takes part in the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlanNode {
    /// Index in `Workflow::nodes`.
    pub(crate) index: usize,
    /// Incoming edges in file order.
    pub(crate) incoming: Vec<PlanEdge>,
    /// Plan index of the target of every outgoing edge, in file order. A target that
    /// has two edges from this step appears twice.
    pub(crate) outgoing: Vec<usize>,
    /// Whether the step's output is given instead of computed.
    pub(crate) reused: bool,
}

/// The steps and edges of one run. Plan indexes follow the order of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) nodes: Vec<PlanNode>,
    /// The trigger, unless the run starts from reused outputs and never needs it.
    pub(crate) trigger: Option<usize>,
}

impl Plan {
    /// Plans a run.
    ///
    /// Without a target, every step reachable from the trigger takes part. With one,
    /// only the steps on a path from the trigger to the target do, and the search
    /// backwards from the target stops at reused steps. Edges into a reused step do not
    /// take part. Steps reached only through other triggers never take part.
    pub(crate) fn build(
        workflow: &Workflow,
        trigger: &str,
        target: Option<&str>,
        reuse: &BTreeMap<String, PortMap>,
    ) -> Result<Self, PlanError> {
        let position: HashMap<&str, usize> = workflow
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| (node.id.as_str(), i))
            .collect();
        let trigger_at = *position
            .get(trigger)
            .ok_or_else(|| PlanError::UnknownTrigger(trigger.to_owned()))?;

        // Edges as (from, to) workflow indexes; edges that name unknown steps are ignored.
        let edges: Vec<Option<(usize, usize)>> = workflow
            .edges
            .iter()
            .map(|e| {
                Some((
                    *position.get(e.from.as_str())?,
                    *position.get(e.to.as_str())?,
                ))
            })
            .collect();

        let count = workflow.nodes.len();
        let mut reachable = vec![false; count];
        reachable[trigger_at] = true;
        let mut stack = vec![trigger_at];
        while let Some(at) = stack.pop() {
            for &(from, to) in edges.iter().flatten() {
                if from == at && !reachable[to] {
                    reachable[to] = true;
                    stack.push(to);
                }
            }
        }

        let is_reused = |i: usize| reuse.contains_key(&workflow.nodes[i].id);
        let included = match target {
            None => reachable,
            Some(id) => {
                let target_at = *position
                    .get(id)
                    .ok_or_else(|| PlanError::UnknownTarget(id.to_owned()))?;
                if !reachable[target_at] {
                    return Err(PlanError::TargetUnreachable(id.to_owned()));
                }
                let mut needed = vec![false; count];
                needed[target_at] = true;
                let mut stack = vec![target_at];
                while let Some(at) = stack.pop() {
                    if is_reused(at) {
                        continue;
                    }
                    for &(from, to) in edges.iter().flatten() {
                        if to == at && reachable[from] && !needed[from] {
                            needed[from] = true;
                            stack.push(from);
                        }
                    }
                }
                needed
            }
        };

        let mut plan_index = vec![None; count];
        let mut nodes = Vec::new();
        for (i, &keep) in included.iter().enumerate() {
            if keep {
                plan_index[i] = Some(nodes.len());
                nodes.push(PlanNode {
                    index: i,
                    incoming: Vec::new(),
                    outgoing: Vec::new(),
                    reused: is_reused(i),
                });
            }
        }
        for (edge, pair) in workflow.edges.iter().zip(&edges) {
            let Some((from, to)) = *pair else { continue };
            let (Some(from), Some(to)) = (plan_index[from], plan_index[to]) else {
                continue;
            };
            if nodes[to].reused {
                continue;
            }
            nodes[to].incoming.push(PlanEdge {
                from,
                output: edge.output.clone(),
                input: edge.input.clone(),
            });
            nodes[from].outgoing.push(to);
        }
        Ok(Self {
            nodes,
            trigger: plan_index[trigger_at],
        })
    }
}

#[cfg(test)]
mod tests {
    use ironpipe_core::{Item, testkit::WorkflowBuilder};

    use super::*;

    fn ids(workflow: &Workflow, plan: &Plan) -> Vec<String> {
        plan.nodes
            .iter()
            .map(|n| workflow.nodes[n.index].id.clone())
            .collect()
    }

    fn sample() -> Workflow {
        WorkflowBuilder::new("graph")
            .node("t1", "trigger")
            .node("t2", "trigger")
            .node("a", "step")
            .node("b", "step")
            .node("c", "step")
            .node("other", "step")
            .edge("t1", "a")
            .edge("a", "b")
            .edge("a", "c")
            .edge("t2", "other")
            .edge("other", "c")
            .build()
    }

    #[test]
    fn only_steps_reachable_from_the_trigger_take_part() {
        let workflow = sample();
        let plan = Plan::build(&workflow, "t1", None, &BTreeMap::new()).unwrap();
        assert_eq!(ids(&workflow, &plan), ["t1", "a", "b", "c"]);
        // `other` does not take part, so c has only the edge from a.
        assert_eq!(plan.nodes[3].incoming.len(), 1);
        assert_eq!(plan.trigger, Some(0));
    }

    #[test]
    fn a_second_trigger_has_its_own_plan() {
        let workflow = sample();
        let plan = Plan::build(&workflow, "t2", None, &BTreeMap::new()).unwrap();
        assert_eq!(ids(&workflow, &plan), ["t2", "c", "other"]);
    }

    #[test]
    fn a_target_keeps_only_its_ancestors() {
        let workflow = sample();
        let plan = Plan::build(&workflow, "t1", Some("b"), &BTreeMap::new()).unwrap();
        assert_eq!(ids(&workflow, &plan), ["t1", "a", "b"]);
    }

    #[test]
    fn reused_steps_stop_the_search_and_lose_their_inputs() {
        let workflow = sample();
        let mut reuse = BTreeMap::new();
        reuse.insert(
            "a".to_owned(),
            PortMap::from([("main".to_owned(), vec![Item::default()])]),
        );
        // The trigger is only needed by `a`, which is reused, so it drops out.
        let plan = Plan::build(&workflow, "t1", Some("b"), &reuse).unwrap();
        assert_eq!(ids(&workflow, &plan), ["a", "b"]);
        assert_eq!(plan.trigger, None);
        assert!(plan.nodes[0].reused && plan.nodes[0].incoming.is_empty());
        assert_eq!(plan.nodes[0].outgoing, [1]);
    }

    #[test]
    fn unknown_and_unreachable_names_are_errors() {
        let workflow = sample();
        let none = BTreeMap::new();
        assert_eq!(
            Plan::build(&workflow, "x", None, &none),
            Err(PlanError::UnknownTrigger("x".into()))
        );
        assert_eq!(
            Plan::build(&workflow, "t1", Some("x"), &none),
            Err(PlanError::UnknownTarget("x".into()))
        );
        assert_eq!(
            Plan::build(&workflow, "t1", Some("other"), &none),
            Err(PlanError::TargetUnreachable("other".into()))
        );
    }
}
