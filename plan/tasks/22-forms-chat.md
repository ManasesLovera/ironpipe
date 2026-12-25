# Task 22: Form and chat triggers

Serve the public form and chat pages described in `DESIGN.md`.

| Field | Value |
| --- | --- |
| Branch | `feat/22-forms-chat` |
| Wave | 6 |
| Depends on | [09](09-ai-step.md), [14](14-workflow-api.md), [15](15-runs-api.md) |
| Unblocks | [24](24-wait-approval.md), [30](30-e2e.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

`crates/server/src/routes/{forms,chat}.rs`, `crates/server/src/pages/**`, `crates/server/tests/pages/**`

## Build

- Render forms on the server so they work without JavaScript. Support text, long text, number, email, date, select, checkbox, and hidden fields.
- Validate on the server and keep typed values after an error.
- Endings: message, redirect, or the last step's output.
- Create a shared page layout in `pages/`, so task 24 can reuse it.
- Build the chat page with a random session ID, history after refresh, typing state, errors, retry, and new conversation.
- Stream AI text when available, and otherwise show the last step's output.
- Run one message per session at a time.
- Support public access or a shared password.
- Add an embeddable chat script with an allowed origin list.
- Apply rate limits, size limits, and simple spam protection.
- Apply the owner's logo, title, and accessible primary color.

## Acceptance

- Script injection tests cover every field, title, option, and chat message.
- Pages pass accessibility checks and work at 360px wide.
- Refreshing after submission does not submit again.
- One visitor cannot read another session.
- Everything in the definition of done in `plan/README.md` is met.
