# Task 51: Fix phase 1 acceptance defects

Fix the four high defects that blocked task 36 final acceptance.

| Field | Value |
| --- | --- |
| Branch | `fix/51-acceptance-defects` |
| Wave | 21 |
| Depends on | None |
| Unblocks | 36 (rerun), 49 |

Read `plan/ACCEPTANCE.md` on branch `feat/36-final-acceptance-restart` for the
reproduction details of D-01 to D-04 before starting, plus `plan/README.md`,
`plan/ARCHITECTURE.md`, `DESIGN.md`, and the files named below.

## Owned files

`crates/core/src/store/workflow.rs`, `crates/core/src/lib.rs`,
`crates/core/src/testkit/**`, `crates/core/tests/**`, `crates/store/src/workflow.rs`,
`crates/store/tests/**`, `crates/server/src/routes/runs.rs`,
`crates/server/src/routes/workflows.rs`, `crates/server/tests/runs/**`,
`crates/server/tests/workflows/**`, `web/src/pages/editor/TestRunDialog.tsx`,
`web/src/pages/editor/editor.test.tsx`, `web/src/pages/workflows/**`,
`web/src/lib/api/types.ts`, `web/src/mocks/**`, `e2e/tests/specs/02-editor.spec.ts`,
`e2e/tests/specs/04-triggers.spec.ts`, `e2e/tests/specs/05-waits-approvals.spec.ts`,
`e2e/tests/specs/01-setup-auth.spec.ts` (only if a helper change is needed),
`docs/guide/api.md`, `.github/pr-assets/51/**`

Do not edit other tasks' files.

## Build

- **D-01 — manual and Test run with empty input:** a manual run with no input must
  pass one empty item, as `docs/guide/triggers/manual.md` and the CLI do. In
  `crates/server/src/routes/runs.rs`, treat a missing or empty `input` array as
  `vec![Item { json: JsonMap::new() }]`; non-empty input is passed unchanged. In
  `web/src/pages/editor/TestRunDialog.tsx`, `parseRunInput("")` (or whitespace only)
  must return one empty item so the dialog shows and sends one item, matching the
  preview and the server. Keep JSON validation for non-empty text. Add server tests
  where a workflow ending in Stop with error fails on empty input instead of
  succeeding with zero items, and web tests for the empty-input parse/submit. Update
  `docs/guide/api.md` if it describes manual run input.
- **D-02 — e2e editor race:** in `e2e/tests/specs/02-editor.spec.ts`, the test that
  reads the workflow ID before navigation (around line 451) must wait for the URL
  to match `/workflows/{id}` before reading the ID, and must not rely on a locator
  that also matches the creation dialog. Check neighboring tests for the same
  pattern and fix them too if present.
- **D-03 — e2e wall-clock wait test:** in `e2e/tests/specs/05-waits-approvals.spec.ts`
  (around lines 57-69), make the `until` value far enough in the future that slow
  machine load cannot consume it before the run reaches the step (for example a
  multi-second margin), and assert the wait actually happened with a matching
  threshold. Keep the test deterministic and reasonably fast.
- **D-04 — Workflow list `last_run`:** add the latest-run data to the workflow list
  API. In `crates/core/src/store/workflow.rs`, add a serializable
  `WorkflowLastRun { id: RunId, status: RunStatus, started_at: Option<DateTime<Utc>> }`
  and `last_run: Option<WorkflowLastRun>` on `WorkflowSummary` (export the type from
  the core crate). In the SQLite `list_workflows`, return the latest run per
  workflow ordered by `created_at DESC, id DESC` (one query or a bounded join per
  page, no unbounded per-row queries), and do the same in the in-memory test store.
  Extend conformance tests for no runs, several runs, other workflows' runs,
  deleted runs, pagination, search, and archived filters. The web list already
  renders `last_run`; update types/mocks/tests as needed and add a browser assertion
  that after a manual run the Workflows list shows the run status instead of
  "No runs yet". Do not change how runs are filtered elsewhere.
- **Tests and checks:** run `cargo fmt --all --check`, workspace Clippy with
  `-D warnings`, targeted Rust tests (core, store, server), web lint, typecheck,
  tests and build. Run `just e2e` at least five consecutive times without retries
  and record every result; all five must pass. If visual output of the Test run
  dialog or Workflows list changes, capture required light/dark screenshots under
  `.github/pr-assets/51/`.

## Acceptance

- D-01 to D-04 are fixed with tests: empty manual/Test input passes one empty item,
  the two e2e races are gone, and the Workflows list shows the latest run from the
  real API (including `started_at` and status) with no N+1 queries.
- `just e2e` passes five consecutive runs without retries; web and Rust checks pass.
- No existing test is weakened, skipped, or deleted; no unrelated behavior changes.
- Everything in the definition of done in `plan/README.md` is met.
