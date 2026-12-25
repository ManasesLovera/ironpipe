# Task 20: Webhook trigger and Respond step

Start workflows from HTTP requests.

| Field | Value |
| --- | --- |
| Branch | `feat/20-webhook-trigger` |
| Wave | 6 |
| Depends on | [14](14-workflow-api.md), [15](15-runs-api.md) |
| Unblocks | [30](30-e2e.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/server/src/routes/hooks.rs`, `crates/server/src/services/listen.rs`, `crates/nodes/src/action/respond.rs`, `crates/server/tests/hooks/**`

## Build

- Match path and method against active triggers.
- Support no authentication, basic, header token, and HMAC signature over the raw body, compared in constant time.
- Pass method, headers, query, body, and client address as one item. Remove authentication headers and cookies from the data.
- Parse JSON, form, and text bodies.
- Implement all response modes, with a wait limit that returns 202 and the run ID.
- Implement the Respond step: status, headers, and JSON, text, redirect, or empty body. Only the first response counts; later ones log a warning.
- Block response headers that could break the connection or set app cookies.
- Return the run ID, and no internal details, on failure.
- Implement test listening: one event for the draft, 120 seconds, cancellable.
- Add CORS settings and per-path rate limits.

## Acceptance

- Tests cover each response mode, authentication type, body type, and limit.
- Publishing or unpublishing takes effect immediately.
- If a run ends without responding, the caller gets a clear response instead of a timeout.
- HMAC tests include a changed body and a missing signature.
- Everything in the definition of done in `plan/README.md` is met.
