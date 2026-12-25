# Task 19: Workflow list and version screens

Help users find, create, and manage workflows.

| Field | Value |
| --- | --- |
| Branch | `feat/19-workflow-list` |
| Wave | 3 |
| Depends on | [10](10-web-foundation.md) |
| Unblocks | [30](30-e2e.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

`web/src/pages/workflows/**`, `web/src/features/versions/**`

## Build

- Build the list with search, sorting, status, last run, and row actions.
- Create workflows blank, from a file, or from a bundled example.
- Add duplicate, export, archive, publish, and unpublish.
- Build the publish dialog with problems, version name, and description.
- Build version history with a readable summary of changed steps and restore into the draft.
- After import, show which credentials must be connected.

## Acceptance

- Component tests cover empty, loading, error, and long lists.
- Invalid files show their problems and create nothing.
- Restore warns when the draft has unpublished changes.
- Everything in the definition of done in `plan/README.md` is met.
