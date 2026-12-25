# Task 11: Suspend, resume, recovery, and sub-workflows

Make runs survive waits, restarts, and crashes.

| Field | Value |
| --- | --- |
| Branch | `feat/11-durability` |
| Wave | 4 |
| Depends on | [04](04-sqlite-store.md), [05](05-engine.md) |
| Unblocks | [23](23-error-workflows.md), [24](24-wait-approval.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/engine/src/{suspend,recovery,subworkflow}.rs`, `crates/engine/tests/durability/**`, and the hooks in `crates/engine/src/{executor,launcher,context}.rs`

## Build

- Save suspended steps with a hashed token and wake time. Release memory while waiting.
- Resume in the exact saved state, using the run's own workflow copy.
- Let other branches continue while one waits. The run becomes waiting when nothing else can run.
- Make resume, timeout, and cancellation race safely, with exactly one winner.
- Recover interrupted runs at startup according to the recovery rules.
- Implement `run_workflow` using the published version, linked to the parent run, with cancellation passed down and a depth limit of 10.
- Reject direct and indirect recursion when it can be detected before running.
- A child workflow that waits keeps its parent waiting, also across restarts.

## Acceptance

- Tests stop the engine at every save point and check the result after a restart.
- 100 concurrent resumes of one token continue the run once.
- An interrupted HTTP step is not repeated; an interrupted Set step is.
- A parent and child both waiting survive a restart.
- Everything in the definition of done in `plan/README.md` is met.
