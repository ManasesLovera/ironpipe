# Task 05: Workflow execution engine

Execute workflow graphs according to the execution rules.

| Field | Value |
| --- | --- |
| Branch | `feat/05-engine` |
| Wave | 3 |
| Depends on | [02](02-core-contracts.md) |
| Unblocks | [11](11-durability.md), [12](12-cli-run.md), [13](13-server-base.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/engine/src/{lib,graph,executor,context,events,launcher}.rs`, `crates/engine/tests/execution/**`

## Build

- Create empty `suspend`, `recovery`, and `subworkflow` modules for task 11 and leave clear hooks for them.
- Build a run plan with only the steps reachable from the chosen trigger.
- Implement delivered and skipped edges, joins, disabled steps, `always_output`, and mock output.
- Run up to 4 ready steps at once with predictable input order.
- Implement retries with fixed and exponential backoff, step timeouts, the run timeout, and all `on_error` modes.
- Implement cancellation that reaches running steps and scripts.
- Implement `NodeContext`, resolving parameters for each item.
- Save state before and after each step, then send the matching event.
- Redact known credential values from saved data, logs, and errors.
- Limit concurrent runs and queue the rest in order.
- Support running up to one selected step, reusing earlier output when given.
- Convert a panic in a step into a failed step.

## Acceptance

- Tests cover linear, branching, joining, diamond, skipped, disabled, and multi-trigger graphs.
- Property tests on random graphs show that every run ends and no step runs twice without a retry.
- Retry and timeout tests use paused time.
- A credential value echoed by a step is stored redacted.
- The final state matches the sequence of events.
- Everything in the definition of done in `plan/README.md` is met.
