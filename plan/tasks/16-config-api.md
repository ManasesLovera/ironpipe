# Task 16: Credentials, variables, and settings API

Manage secrets and configuration.

| Field | Value |
| --- | --- |
| Branch | `feat/16-config-api` |
| Wave | 5 |
| Depends on | [08](08-http-node.md), [09](09-ai-step.md), [13](13-server-base.md) |
| Unblocks | [25](25-telegram.md), [29](29-settings-ui.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/server/src/routes/{credentials,config}.rs`, `crates/server/src/credential_types.rs`, `crates/server/tests/config/**`

## Build

- Define credential types with form fields: basic, bearer, header, OpenAI-compatible, and Telegram bot.
- Create, rename, replace, and delete credentials. Reads return metadata and which secret fields are set, never values.
- Updating without a secret field keeps its old value.
- Show which workflows use a credential, and require confirmation to delete one in use.
- Implement connection tests with short timeouts and safe error messages.
- Implement variables and typed settings: timezone, retention, public URL, and concurrency. Report which changes need a restart.
- Provide the model list route for AI credentials.

## Acceptance

- Tests search every response and log for a known secret and find nothing.
- Invalid settings are rejected without a partial save.
- Each credential type with a connection test has a passing and a failing case against a mock server.
- Everything in the definition of done in `plan/README.md` is met.
