# Task 28: Run history and debugging

Help users understand what happened.

| Field | Value |
| --- | --- |
| Branch | `feat/28-runs-ui` |
| Wave | 6 |
| Depends on | [15](15-runs-api.md), [17](17-canvas.md), [18](18-inspector.md) |
| Unblocks | [30](30-e2e.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

`web/src/pages/runs/**`, `web/src/features/run-detail/**`

## Build

- Build the global and per-workflow lists with filters, live updates, and links that keep the filters.
- Open a run on a read-only canvas with statuses and data for each step.
- Show a timeline with durations, attempts, waits, and logs.
- Put the failed step and its message first.
- Add cancel, retry, delete, and open parent or child runs.
- Add debug in editor: load a run's data as mock data in the draft after confirmation.
- Show when saved data was removed by settings or retention.

## Acceptance

- Filters survive a refresh and the back button.
- Runs open with the workflow version they used, even if the draft changed.
- Lists with 10,000 runs load by page.
- The screens work on phones.
- Everything in the definition of done in `plan/README.md` is met.
