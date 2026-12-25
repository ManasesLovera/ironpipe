# Task 02: Core types, traits, and test kit

Turn the contracts into code that every other crate can build against.

| Field | Value |
| --- | --- |
| Branch | `feat/02-core-contracts` |
| Wave | 2 |
| Depends on | [01](01-scaffold.md) |
| Unblocks | [03](03-script-engine.md), [04](04-sqlite-store.md), [05](05-engine.md), [06](06-logic-nodes.md), [07](07-script-node.md), [08](08-http-node.md), [09](09-ai-step.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/core/**`

## Build

- Implement the workflow format with serde, rejecting unknown fields and reporting JSON paths.
- Implement IDs, items, statuses, run events, errors, credentials with redacted `Debug`, scopes, limits, and trigger responses.
- Implement every trait in the architecture file, plus typed records for the store traits.
- Implement `NodeRegistry` and serializable descriptors.
- Implement validation: unique IDs, known types, existing edge ends and ports, no cycles, trigger rules, required parameters, retry limits, and timezone. Return all problems at once.
- Report a step that no trigger reaches as a warning, not an error.
- Build the `testkit` feature: in-memory fakes for all stores, a fake script engine, a fake clock, a node context builder, and workflow builders.
- Write one reusable conformance test suite for the store traits, so task 04 can run it against SQLite.

## Acceptance

- The example in the architecture file parses and round-trips with the same meaning.
- Every validation rule has a passing and a failing test.
- Property tests show that random invalid JSON never panics.
- The fakes pass the conformance suite.
- No type prints a credential value through `Debug` or `Display`.
- Everything in the definition of done in `plan/README.md` is met.
