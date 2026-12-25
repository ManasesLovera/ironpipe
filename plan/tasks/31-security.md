# Task 31: Security review and fixes

Find and fix security problems before release.

| Field | Value |
| --- | --- |
| Branch | `feat/31-security` |
| Wave | 9 |
| Depends on | [30](30-e2e.md) |
| Unblocks | [35](35-packaging.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`docs/security.md`, `crates/server/tests/security/**`, `fuzz/**`; fixes in other files after orchestrator approval

## Build

- Write a threat model for the owner session, public pages, webhooks, scripts, secrets, imported workflows, and AI output.
- Test each rule in the security section of the architecture file with real requests.
- Check injection, cross-site requests, path traversal, redirects, private network access, token guessing, race conditions, and resource exhaustion.
- Fuzz the workflow parser, template parser, cURL parser, and webhook body parsing.
- Try to escape or exhaust the script sandbox.
- Search the database, logs, exports, and backups for known test secrets.
- Check dependencies for known problems and licenses.

## Acceptance

- Every finding has a severity, a reproduction, and a fix or a written reason for accepting it.
- No critical or high finding stays open.
- Every fix has a regression test.
- Fuzz targets run in CI for a short, fixed time.
- Everything in the definition of done in `plan/README.md` is met.
