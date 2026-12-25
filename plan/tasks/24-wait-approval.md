# Task 24: Wait and Approval steps

Pause workflows for time, events, forms, or people.

| Field | Value |
| --- | --- |
| Branch | `feat/24-wait-approval` |
| Wave | 7 |
| Depends on | [11](11-durability.md), [13](13-server-base.md), [22](22-forms-chat.md) |
| Unblocks | [30](30-e2e.md), [34](34-operations.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

`crates/nodes/src/logic/{wait,approval}.rs`, `crates/server/src/routes/resume.rs`, `crates/server/src/services/timers.rs`, `crates/server/tests/resume/**`

## Build

- Wait for a duration, until a time, for a webhook call, or for a form submission, with an optional timeout.
- Approval shows a message, details, two buttons, and an optional comment.
- Deliver the resume link before pausing: through the webhook response, or by an HTTP call to a chosen address with an optional credential. Also show it to the owner in the run detail.
- Implement the resume routes with single-use tokens and clear pages for used, expired, and unknown links.
- Wake due timers with one efficient service, including those that became due while the app was off.
- Never resume on a page view.

## Acceptance

- Every wait type survives a restart.
- Opening an approval link 10 times changes nothing; submitting it twice acts once.
- Unknown and used tokens reveal nothing about the workflow.
- 10,000 waiting timers do not delay a due one noticeably; record the measurement.
- Everything in the definition of done in `plan/README.md` is met.
