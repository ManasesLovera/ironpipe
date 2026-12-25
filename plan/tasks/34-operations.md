# Task 34: Backup, retention, and monitoring

Make the app safe to run for a long time.

| Field | Value |
| --- | --- |
| Branch | `feat/34-operations` |
| Wave | 8 |
| Depends on | [12](12-cli-run.md), [13](13-server-base.md), [15](15-runs-api.md), [24](24-wait-approval.md) |
| Unblocks | [35](35-packaging.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/server/src/services/retention.rs`, `crates/server/src/ops/**`, `crates/cli/src/{backup,doctor}.rs`, `docs/operations.md`, `crates/server/tests/ops/**`

## Build

- Delete old runs by the retention setting, without touching active or waiting runs. Work in small batches.
- Add online `backup` and offline `restore` commands. Include the key only when requested, with a warning.
- Add a `doctor` command for configuration, permissions, database health, key match, and disk space.
- Add structured logs, log levels, and an optional metrics route that is off by default.
- Back up the database automatically before a migration.
- Document upgrades, reverse proxies, moving servers, and disaster recovery.

## Acceptance

- A backup taken during active runs restores to a working app.
- Restore refuses to overwrite data without confirmation.
- Metrics and logs contain no workflow data or secrets.
- Retention does not noticeably slow active runs.
- Everything in the definition of done in `plan/README.md` is met.
