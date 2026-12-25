# Task 26: Expression and code editors

Make expressions easy to write and check.

| Field | Value |
| --- | --- |
| Branch | `feat/26-expression-editor` |
| Wave | 6 |
| Depends on | [15](15-runs-api.md), [18](18-inspector.md) |
| Unblocks | [30](30-e2e.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

`web/src/features/expressions/**`

## Build

- Build a CodeMirror expression field with highlighting for text mixed with `{{ }}`.
- Suggest `$` names, earlier steps, and fields found in real run data.
- Show the resolved result for a chosen item, with errors in place.
- Insert expressions by dragging from the data viewer, or with a keyboard action.
- Switch between fixed value and expression without losing content.
- Build the JavaScript editor with completion, errors by line, a full-size view, and a test action.
- Load the editor only when needed to keep the first page small.
- Connect it through the interface from task 18.

## Acceptance

- Suggestions list only steps that come before the current one.
- Field names with spaces or quotes produce valid expressions.
- Fast typing sends few preview requests, and old replies never replace new ones.
- The keyboard can always leave the editor, and the page says how.
- Everything in the definition of done in `plan/README.md` is met.
