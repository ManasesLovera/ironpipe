# Task 07: JavaScript step

Let users transform data with JavaScript.

| Field | Value |
| --- | --- |
| Branch | `feat/07-script-node` |
| Wave | 3 |
| Depends on | [02](02-core-contracts.md) |
| Unblocks | [12](12-cli-run.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/nodes/src/action/script.rs`

## Build

- Modes: once for all items, or once for each item.
- Accept an object or an array of objects. Wrap them as items automatically.
- Explain invalid return values with the received type and a short example.
- Attach console output to the step log.
- Include a useful default script in the descriptor.

## Acceptance

- Both modes are tested through the node context, including errors and empty input.
- Returning a number, text, null, or a nested array gives a clear error.
- Script errors include the line number.
- Everything in the definition of done in `plan/README.md` is met.
