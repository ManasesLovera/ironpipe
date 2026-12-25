# Task 03: QuickJS script engine

Run expressions and scripts safely inside the process.

| Field | Value |
| --- | --- |
| Branch | `feat/03-script-engine` |
| Wave | 3 |
| Depends on | [02](02-core-contracts.md) |
| Unblocks | [12](12-cli-run.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/script/**`

## Build

- Implement `ScriptEngine` with `rquickjs`.
- Parse `{{ }}` templates properly, including strings, nested braces, and template literals inside expressions. Do not use a regular expression.
- Resolve nested objects and arrays, and keep the result type for single expressions.
- Expose every name in the expression table. Load `$steps` lazily to avoid copying large data.
- Run in blocking workers with a bounded pool. A stuck script must not block the async runtime.
- Enforce time, memory, stack, and output limits, and stop on cancellation.
- Use a fresh context for each run so no state leaks between runs. Cache compiled code only if measurements justify it.
- Capture `console.log` with a size limit.
- Report syntax and runtime errors with line and column relative to the user's source.
- Do not enable module loading or expose any host function beyond the documented names.

## Acceptance

- Infinite loops, huge allocations, deep recursion, and huge output end with a clear error, and the next script works.
- Tests prove that files, network, process, and environment are unreachable.
- Two concurrent scripts cannot see each other's globals.
- A benchmark covers a small expression and a script over 1,000 items.
- Everything in the definition of done in `plan/README.md` is met.
