# Task 23: Error workflows and Run workflow step

React to failures and reuse workflows.

| Field | Value |
| --- | --- |
| Branch | `feat/23-error-workflows` |
| Wave | 6 |
| Depends on | [11](11-durability.md), [14](14-workflow-api.md) |
| Unblocks | [30](30-e2e.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/server/src/services/error_workflows.rs`, `crates/nodes/src/action/run_workflow.rs`, `crates/server/tests/error_workflows/**`

## Build

- When a published run fails, start its error workflow with the workflow, run ID, link, failed step, message, and time.
- Do not start error workflows for manual runs, cancelled runs, or failures of an error workflow.
- Start one error run per failed run, also after a restart.
- Limit repeated notifications when a workflow fails constantly, and count the skipped ones.
- Implement the Run workflow step: once for all items or once per item, wait or continue, with a concurrency setting.
- Show a clear error if the target is not published or has no workflow call trigger.

## Acceptance

- Tests prove that error workflows cannot loop.
- Child errors name the child run and step.
- Per-item results keep the input order.
- Continuing without waiting still links the parent and child runs.
- Everything in the definition of done in `plan/README.md` is met.
