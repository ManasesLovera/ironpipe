# Task 15: Runs API and live events

Start, follow, and inspect runs.

| Field | Value |
| --- | --- |
| Branch | `feat/15-runs-api` |
| Wave | 5 |
| Depends on | [08](08-http-node.md), [13](13-server-base.md) |
| Unblocks | [20](20-webhook-trigger.md), [22](22-forms-chat.md), [26](26-expression-editor.md), [27](27-editor-integration.md), [28](28-runs-ui.md), [34](34-operations.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/server/src/routes/{runs,events,tools}.rs`, `crates/server/tests/runs/**`

## Build

- Implement manual runs of the draft with optional input, chosen trigger, and target step.
- Implement run list, detail, delete, cancel, and retry. Retry uses the original trigger data and lets the caller choose the original or current version.
- Return large step data on request, not in the run detail.
- Implement server-sent events with a first snapshot, heartbeats, reconnect by event ID, and cleanup when clients leave.
- Implement the expression preview route with the same limits as real expressions, and the cURL import route.
- Slow clients must not slow down a run.

## Acceptance

- A client that disconnects and reconnects ends with the correct final state.
- A finished run's event stream gives a snapshot and closes.
- Deleting an active run returns a conflict.
- Expression preview cannot read credentials.
- Everything in the definition of done in `plan/README.md` is met.
