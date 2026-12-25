# Task 27: Complete the editor

Join the canvas, inspector, and API into the working editor.

| Field | Value |
| --- | --- |
| Branch | `feat/27-editor-integration` |
| Wave | 6 |
| Depends on | [14](14-workflow-api.md), [15](15-runs-api.md), [17](17-canvas.md), [18](18-inspector.md) |
| Unblocks | [30](30-e2e.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

`web/src/pages/editor/**`, `web/src/features/run-live/**`

## Build

- Load and save drafts automatically with a visible state, retry, and conflict resolution.
- Add the top bar, publish action, problem list, and workflow settings.
- Run a workflow or a single step, choose the trigger, provide input, and cancel.
- Show live status, item counts, taken paths, and errors on the canvas.
- Add listen for test event with its address and a countdown.
- Add a test chat panel for chat workflows and links to the public form and chat pages.
- Warn before leaving only when changes are not saved.
- On small screens, show the workflow read-only with test runs and history.

## Acceptance

- Tests cover a lost connection during a save and a run.
- Two tabs editing one workflow never overwrite each other silently.
- Undo still works after automatic saves.
- The live view matches the run detail after every run.
- Everything in the definition of done in `plan/README.md` is met.
