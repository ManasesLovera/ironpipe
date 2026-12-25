# Task 14: Workflow and version API

Manage drafts, versions, and publishing.

| Field | Value |
| --- | --- |
| Branch | `feat/14-workflow-api` |
| Wave | 5 |
| Depends on | [06](06-logic-nodes.md), [13](13-server-base.md) |
| Unblocks | [20](20-webhook-trigger.md), [21](21-scheduler.md), [22](22-forms-chat.md), [23](23-error-workflows.md), [25](25-telegram.md), [27](27-editor-integration.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/server/src/routes/workflows.rs`, `crates/server/tests/workflows/**`

## Build

- Implement list with search, sorting, and paging; create, read, save, duplicate, archive, import, and export.
- Save drafts even when incomplete, and return their problems. Block publishing until errors are fixed.
- Return a revision conflict with the current revision when another tab saved first.
- Implement publish with a version name, unpublish, version list, and restore into the draft.
- Tell services about publish changes through an internal notification so triggers update without a restart.
- Replace trigger paths when duplicating, and when an imported path is already used.
- Exports leave out credential names and values, and list the credential types that must be connected.

## Acceptance

- API tests cover the whole life of a workflow and each error code.
- Two concurrent saves with one revision give one success and one conflict.
- An archived workflow has no active triggers.
- An exported workflow can be imported and published after connecting credentials.
- Everything in the definition of done in `plan/README.md` is met.
