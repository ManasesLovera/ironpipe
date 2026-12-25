//! Random graphs: every run ends, and every step runs exactly as the rules say.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;

use ironpipe_core::{Edge, RunStatus, StepStatus, Workflow, testkit::WorkflowBuilder};
use proptest::prelude::*;
use serde_json::json;

use crate::harness::{Harness, status, step, trigger};

const PORTS: [&str; 2] = ["a", "b"];

#[derive(Debug, Clone)]
struct Graph {
    nodes: usize,
    /// Which of the two outputs each step puts items on.
    emits: Vec<[bool; 2]>,
    /// `(from, output, to)` with `from < to`, so there are no cycles.
    edges: Vec<(usize, usize, usize)>,
}

fn graph() -> impl Strategy<Value = Graph> {
    (2usize..=9).prop_flat_map(|nodes| {
        (
            Just(nodes),
            prop::collection::vec(any::<[bool; 2]>(), nodes),
            prop::collection::vec((0..nodes, 0..2usize, 0..nodes), 0..24),
        )
            .prop_map(|(nodes, emits, edges)| {
                let edges: BTreeSet<_> = edges
                    .into_iter()
                    .filter_map(|(a, port, b)| (a < b).then_some((a, port, b)))
                    .collect();
                Graph {
                    nodes,
                    emits,
                    edges: edges.into_iter().collect(),
                }
            })
    })
}

fn name(i: usize) -> String {
    if i == 0 {
        "t".to_owned()
    } else {
        format!("n{i}")
    }
}

fn workflow(g: &Graph) -> Workflow {
    let mut builder = WorkflowBuilder::new("random");
    for i in 0..g.nodes {
        let emit: Vec<_> = (0..2)
            .filter(|p| g.emits[i][*p])
            .map(|p| PORTS[p])
            .collect();
        let params = json!({ "outputs": PORTS, "emit": emit });
        builder = builder.spec(if i == 0 {
            trigger("t").with_params(params)
        } else {
            step(&name(i)).with_params(params)
        });
    }
    let mut wf = builder.build();
    wf.edges = g
        .edges
        .iter()
        .map(|&(from, port, to)| Edge {
            from: name(from),
            output: PORTS[port].to_owned(),
            to: name(to),
            input: "main".to_owned(),
        })
        .collect();
    wf
}

/// The rules written out again, independently of the engine: the steps that run, and
/// the steps that take part but are skipped.
fn expected(g: &Graph) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let mut reachable = BTreeSet::from([0]);
    for &(from, _, to) in &g.edges {
        // Edges go forward, so one pass in order of `from` is not enough; repeat.
        let _ = (from, to);
    }
    loop {
        let before = reachable.len();
        for &(from, _, to) in &g.edges {
            if reachable.contains(&from) {
                reachable.insert(to);
            }
        }
        if reachable.len() == before {
            break;
        }
    }
    let (mut runs, mut skipped) = (BTreeSet::from([0]), BTreeSet::new());
    for node in 1..g.nodes {
        if !reachable.contains(&node) {
            continue;
        }
        let delivered = g
            .edges
            .iter()
            .any(|&(from, port, to)| to == node && runs.contains(&from) && g.emits[from][port]);
        if delivered {
            runs.insert(node);
        } else {
            skipped.insert(node);
        }
    }
    (runs, skipped)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn every_run_ends_and_no_step_runs_twice(g in graph()) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        runtime.block_on(async {
            let h = Harness::new();
            let wf = workflow(&g);
            let finished = tokio::time::timeout(std::time::Duration::from_secs(60), h.run(&wf))
                .await
                .expect("the run must end");
            let (id, result) = finished;
            prop_assert_eq!(result.status, RunStatus::Success, "{:?}", result.error);

            let (runs, skipped) = expected(&g);
            let state = h.state(id).await;
            for node in 0..g.nodes {
                let id = name(node);
                let wanted = if runs.contains(&node) {
                    Some(StepStatus::Success)
                } else if skipped.contains(&node) {
                    Some(StepStatus::Skipped)
                } else {
                    None
                };
                prop_assert_eq!(status(&state, &id), wanted, "step {}", id);
                prop_assert_eq!(h.probe.started(&id), usize::from(runs.contains(&node)), "step {}", id);
            }
            let seqs: Vec<u64> = state.steps.iter().map(|s| s.seq).collect();
            prop_assert!(seqs.windows(2).all(|w| w[0] < w[1]));
            Ok(())
        })?;
    }
}
