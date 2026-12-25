# Task 17: Workflow canvas

Build the canvas from `DESIGN.md` with mock data.

| Field | Value |
| --- | --- |
| Branch | `feat/17-canvas` |
| Wave | 3 |
| Depends on | [10](10-web-foundation.md) |
| Unblocks | [27](27-editor-integration.md), [28](28-runs-ui.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

`web/src/features/canvas/**`, `web/src/features/editor-state/**`

## Build

- Create the editor state: workflow, selection, undo, redo, dirty state, and problems. Keep it independent from React Flow types.
- Build nodes, ports, edges, labels, all node states, and the compact view for low zoom.
- Support add, connect, insert on an edge, move, duplicate, disable, rename, and delete.
- Copy and paste steps as JSON, including between workflows, with new IDs and updated `$steps` references.
- Build the add-step menu with search, groups, and drop-to-add.
- Block invalid connections, including cycles, and explain why.
- Implement tidy up, fit, zoom, optional minimap, and every listed shortcut.
- Implement the keyboard way to connect steps and screen reader announcements.

## Acceptance

- State logic has unit tests, including undo across every operation.
- 200 nodes can be panned and dragged smoothly; record the measurement.
- Every canvas operation works with only the keyboard.
- Searching for http lists HTTP Request first.
- Everything in the definition of done in `plan/README.md` is met.
