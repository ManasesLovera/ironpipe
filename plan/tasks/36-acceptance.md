# Task 36: Final acceptance

Confirm that the finished app matches the plan. Parked: this task was stopped after
three rejected rounds and is superseded by [49](49-acceptance-round-2.md).

| Field | Value |
| --- | --- |
| Branch | `docs/36-acceptance` |
| Wave | 11 |
| Depends on | [35](35-packaging.md) |
| Unblocks | None |

Read `plan/README.md` and `plan/ARCHITECTURE.md`, plus `DESIGN.md`, before starting.

## Owned files

`plan/ACCEPTANCE.md`

## Build

- Start from a clean clone, build it, and follow only the user documentation.
- Check every acceptance item in every task again and record the evidence.
- Build the support chatbot, contact form, schedule, and webhook examples by hand in the browser.
- Restart during a waiting approval, then complete it.
- Review every screen against `DESIGN.md` in both themes, on desktop and phone sizes.
- Compare the result with the decisions in `RESEARCH.md`.
- List defects by severity. The orchestrator creates fix tasks and repeats this task until it passes.

## Acceptance

- `just check` and `just e2e` pass from the clean clone.
- No critical or high defect is open, and remaining ones are listed for the user.
- No placeholder text, mock data, or unfinished screen is left in the release build.
- The report clearly separates what was tested from what was not.
- Everything in the definition of done in `plan/README.md` is met.
