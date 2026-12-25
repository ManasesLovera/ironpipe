# Task 21: Schedule trigger

Run workflows on time.

| Field | Value |
| --- | --- |
| Branch | `feat/21-scheduler` |
| Wave | 6 |
| Depends on | [14](14-workflow-api.md) |
| Unblocks | [30](30-e2e.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/triggers/src/schedule/**`, `crates/server/src/services/scheduler.rs`, `crates/server/src/routes/schedules.rs`, `crates/server/tests/scheduler/**`

## Build

- Support intervals and five-field cron, using the workflow timezone.
- Calculate the next times and expose them through `POST /api/schedules/preview`.
- Handle daylight saving: a skipped time runs once at the next valid time, and a repeated time runs once.
- Save each fire time together with a queued run, so a restart neither repeats nor loses it.
- Implement missed-run policies: skip, or run the latest one.
- Add an option to skip when the previous run is still active.
- React to publish changes and system clock changes. Sleep until the next event instead of polling every second.

## Acceptance

- Fake clock tests cover both daylight saving changes, leap days, restarts, and clock jumps.
- 1,000 schedules use almost no processor time while idle; record the measurement.
- Intervals do not drift.
- Everything in the definition of done in `plan/README.md` is met.
