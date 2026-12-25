# Task 04: SQLite storage

Persist everything in one SQLite file.

| Field | Value |
| --- | --- |
| Branch | `feat/04-sqlite-store` |
| Wave | 3 |
| Depends on | [02](02-core-contracts.md) |
| Unblocks | [11](11-durability.md), [12](12-cli-run.md), [13](13-server-base.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/store/**`

## Build

- Write embedded migrations for every table, with foreign keys and indexes for run lists, due timers, and trigger lookup.
- Implement all store traits.
- Use WAL mode, a busy timeout, and one writer path that avoids lock errors.
- Saving a draft checks the revision and returns a conflict if it changed.
- Publishing creates a version and replaces its active triggers in one transaction. A path already in use returns a conflict that names the other workflow.
- Claiming a suspension succeeds exactly once under concurrency.
- Page run lists by cursor and filter by workflow, status, mode, and date.
- Provide retention deletion in small batches and a safe online backup.
- Refuse to open a database from a newer app version.

## Acceptance

- The conformance suite passes on a temporary file database.
- A test with 50 concurrent writers finishes without lock errors.
- Data survives reopening after an abrupt drop.
- Query plans for the main lists use indexes.
- Everything in the definition of done in `plan/README.md` is met.
