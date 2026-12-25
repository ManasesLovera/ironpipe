# Task 06: Trigger and logic steps

Implement the pure steps and all trigger descriptors.

| Field | Value |
| --- | --- |
| Branch | `feat/06-logic-nodes` |
| Wave | 3 |
| Depends on | [02](02-core-contracts.md) |
| Unblocks | [12](12-cli-run.md), [14](14-workflow-api.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/nodes/src/triggers/**`, `crates/nodes/src/conditions.rs`, `crates/nodes/src/logic/{set,filter,merge,if_,switch,stop}.rs`

## Build

- Trigger descriptors with parameters: webhook path, method, authentication, and response mode; schedule interval or cron and missed-run policy; form title, fields, and ending; chat path, welcome message, and access; Telegram credential and allowed chats.
- Response modes are `immediate`, `last_step`, and `respond_step`.
- Trigger paths default to a random, hard-to-guess value.
- Set: add, replace, remove, or keep only listed fields, with dot paths and typed values.
- If and Filter: one expression, or a list of conditions joined by all or any. Operators cover text, numbers, booleans, dates, lists, and existence.
- Switch: ordered rules with named outputs, first match or all matches, and a fallback.
- Merge: append, combine by position, or combine by matching field, for two inputs.
- Stop with error: a custom message that is not retryable.
- Share one condition evaluator across If, Filter, and Switch.

## Acceptance

- Each step has tests for normal, empty, missing-field, and wrong-type input.
- Comparisons never silently convert types; the error says how to fix it.
- Dot paths such as `__proto__` cannot change object prototypes when data reaches scripts.
- Descriptor snapshots are committed.
- Everything in the definition of done in `plan/README.md` is met.
