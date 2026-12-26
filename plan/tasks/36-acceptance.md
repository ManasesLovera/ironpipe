# Task 36: Final acceptance

Confirm that the finished app matches the plan.

| Field | Value |
| --- | --- |
| Branch | `docs/36-acceptance` |
| Wave | 11 |
| Depends on | [35](35-packaging.md) |
| Unblocks | None |

Read `plan/README.md`, `plan/ARCHITECTURE.md`, `plan/AGENTS.md`, and `DESIGN.md`
before starting.

## Owned files

`plan/ACCEPTANCE.md`

## Build

- **Base commit:** Record the exact `main` commit hash the clean clone uses at the
  start. Do not edit any file other than `plan/ACCEPTANCE.md`; when a defect is
  found, record it with reproduction steps and file hints instead of fixing it.
- **Clean clone:** Clone the repository fresh under `~/.cache/ironpipe-orch/`,
  build it, and follow only the user documentation. Never use the main checkout's
  build directory and never touch the user's dev instance on ports 7878/5173.
- **Automated checks:** Run `just check` as one command from the clean clone and
  record its literal exit code and real test counts. A check that returns non-zero
  is a failure; never claim it passed, and never report "no high defects" while any
  required check fails. If host load causes timeouts, rerun the affected command
  with bounded workers, record both attempts, and make sure every test file
  actually ran (the web suite has 30 files; do not present a subset as the full
  suite). Run `just e2e` and, if time permits, five consecutive runs; record every
  result including flakes.
- **Per-item evidence:** Add a table with one row per acceptance item in every task
  file 01 to 35, each with evidence (command, test name, HTTP response, or
  observation) or "not verified". Grouped summaries are not enough.
- **Examples by hand:** Build the support chatbot, contact form, schedule, and
  webhook examples in the editor by hand, not through an API/import script.
  Publish them and exercise each one, including waiting for or firing the schedule
  workflow at least once. Record what happened.
- **Waits and restart:** Restart the server during a waiting approval, then
  complete the approval and confirm the resume link works once.
- **Visual review:** Review every screen against `DESIGN.md` in both themes, on
  desktop and phone sizes. For public pages, force dark theme with
  `page.emulateMedia({ colorScheme: "dark" })` before capturing; confirm the dark
  images differ from the light ones (compare hashes) and look at every screen.
  Commit no capture script; keep screenshots under
  `~/.cache/ironpipe-orch/36-shots/` and list them in the report.
- **Research comparison:** Compare the result with the decisions in `RESEARCH.md`.
- **Defects:** List defects by severity with reproduction steps and file hints.
  The orchestrator creates fix tasks and repeats this task until no critical or
  high defect remains open.

## Acceptance

- `just check` and `just e2e` pass from the clean clone with exit code 0, and all
  attempts and counts are recorded accurately.
- Every task acceptance item has its own evidence row or an explicit "not
  verified"; dark screenshots were captured in dark mode and reviewed.
- The four examples were built by hand and each was exercised, including the
  schedule; the approval restart was tested and completed.
- No critical or high defect is open, and remaining ones are listed for the user.
- No placeholder text, mock data, or unfinished screen is left in the release
  build. The report clearly separates what was tested from what was not.
- Everything in the definition of done in `plan/README.md` is met.
