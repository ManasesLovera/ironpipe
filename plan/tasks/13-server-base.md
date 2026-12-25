# Task 13: Server, authentication, and setup

Provide a secure server that other API tasks extend.

| Field | Value |
| --- | --- |
| Branch | `feat/13-server-base` |
| Wave | 4 |
| Depends on | [04](04-sqlite-store.md), [05](05-engine.md) |
| Unblocks | [14](14-workflow-api.md), [15](15-runs-api.md), [16](16-config-api.md), [24](24-wait-approval.md), [34](34-operations.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/server/src/{lib,state,error,config,auth,secrets,middleware}.rs`, `crates/server/src/routes/{setup,auth,assets,node_types}.rs`, `crates/server/tests/base/**`, `crates/cli/src/serve.rs`

## Build

- Load configuration with the documented precedence and validate it at startup.
- Build `AppState` with all stores, engine, script engine, registry, and secret service.
- Implement credential encryption, key creation with safe permissions, and key rotation. Bind each ciphertext to its credential ID.
- Refuse to start with a clear message if the key does not match the database.
- Implement setup, login, logout, password change, sessions, and API tokens. Setup can succeed only once, also under concurrency.
- Require a setup code printed in the terminal when listening on a non-local address.
- Add login rate limits, origin checks, body limits, request IDs, security headers, and the shared error format.
- Serve embedded web files with compression, caching, and a fallback for app routes.
- Implement the code behind `ironpipe serve`, with graceful shutdown, and `ironpipe reset-password` for local recovery.

## Acceptance

- Tests cover setup races, wrong passwords, expired sessions, revoked tokens, and requests from other origins.
- Every `/api` route is private unless listed as public. A test checks the whole router.
- Key and database files have private permissions.
- Swapping two encrypted values in the database makes decryption fail.
- Everything in the definition of done in `plan/README.md` is met.
