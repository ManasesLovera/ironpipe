# Task 25: Telegram trigger and message step

Connect chatbots to Telegram.

| Field | Value |
| --- | --- |
| Branch | `feat/25-telegram` |
| Wave | 6 |
| Depends on | [14](14-workflow-api.md), [16](16-config-api.md) |
| Unblocks | [30](30-e2e.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/triggers/src/telegram/**`, `crates/server/src/services/telegram.rs`, `crates/nodes/src/action/telegram.rs`, `crates/server/tests/telegram/**`

## Build

- Receive messages by long polling, so no public address is needed.
- Use one poller per bot credential, and send updates to every matching workflow.
- Save the update position only after runs are stored, and ignore duplicates.
- Filter by allowed chat IDs and commands.
- Give each chat a stable session ID that works with AI memory.
- Send text with optional formatting, reply, and buttons. Split long messages safely.
- Respect rate limits and reconnect with increasing delays.
- Explain clearly when a bot already has a webhook or another poller.

## Acceptance

- A mock Telegram server covers duplicates, restarts, rate limits, wrong tokens, and conflicts.
- Bot tokens never appear in errors or logs, including request URLs.
- Unpublishing the last workflow stops the poller.
- Everything in the definition of done in `plan/README.md` is met.
