# Task 08: HTTP Request step

Call any HTTP API reliably.

| Field | Value |
| --- | --- |
| Branch | `feat/08-http-node` |
| Wave | 3 |
| Depends on | [02](02-core-contracts.md) |
| Unblocks | [12](12-cli-run.md), [15](15-runs-api.md), [16](16-config-api.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/nodes/src/action/http.rs`, `crates/nodes/src/action/http/**`

## Build

- Support common methods, query, headers, and JSON, form, or raw text bodies.
- Support basic, bearer, and custom header credentials.
- Parse the response as automatic, JSON, or text, optionally with status and headers.
- Allow per-item requests with a concurrency setting, keeping item order.
- Offer timeout, redirect, and maximum response size settings.
- Mark connection errors, 408, 425, 429, and 5xx as retryable, and respect `Retry-After` within a limit.
- Do not forward credentials when a redirect changes origin.
- Implement private network blocking at connection time, covering redirects and DNS results.
- Provide a cURL import function that turns a command into parameters without running a shell.

## Acceptance

- Tests use a local mock server and cover every body type, authentication type, retry class, and limit.
- Blocking tests cover IPv4, IPv6, mapped addresses, and a redirect to a private address.
- cURL parsing has table tests with quotes and line continuations.
- Errors never include authorization headers.
- Everything in the definition of done in `plan/README.md` is met.
