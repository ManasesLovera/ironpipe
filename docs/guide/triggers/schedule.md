# Schedule trigger

Starts a workflow on an interval or a cron schedule. Settings:
[Schedule trigger reference](../../reference/steps/trigger-schedule.md).

Schedules run only for published workflows. The scheduler reloads when a
workflow is published, unpublished, or archived, without a restart.

## Input

A scheduled run starts with one item:

```json
{ "scheduled_at": "2026-12-25T12:00:00Z" }
```

`scheduled_at` is the fire time in RFC 3339.

## Settings

- **Schedule type**: `interval` or `cron`.
- **Interval**: time between runs in milliseconds. The default is
  3600000 (one hour).
- **Cron expression**: five fields (minute, hour, day of month, month,
  day of week) evaluated in the workflow timezone.
- **Missed-run policy**: `skip` saves missed fire times without running;
  `run_latest` starts one run for the latest missed time. A fire time up
  to the on-time grace period late counts as on time and runs.
- **Skip if still running**: skips a fire while a previous run of the
  same trigger is still active.

A fire time is saved in the same transaction as its queued run, so a
restart neither repeats nor loses a scheduled run.

## Preview times

`POST /api/schedules/preview` returns the next fire times for a cron
expression. The body accepts `cron`, an optional `timezone`, and an
optional `count` from 1 to 50 (default 5).

```json
{ "cron": "0 9 * * 1-5", "timezone": "America/Santo_Domingo" }
```

## Example

[daily-report.json](../../../examples/daily-report.json) runs every day at
08:00 in `America/Santo_Domingo`:

```json
{
  "id": "schedule",
  "type": "trigger.schedule",
  "type_version": 1,
  "name": "Every morning at 8",
  "params": {
    "mode": "cron",
    "cron": "0 8 * * *",
    "missed_run_policy": "skip",
    "skip_if_running": true
  }
}
```
