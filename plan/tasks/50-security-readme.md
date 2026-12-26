# Task 50: Security audit and final README

Audit the finished app, fix what the audit finds, and write the final README.

| Field | Value |
| --- | --- |
| Branch | `docs/50-security-readme` |
| Wave | 20 |
| Depends on | 49 |
| Unblocks | None |

Read `README.md`, `CHANGELOG.md`, `docs/security.md`, `plan/ARCHITECTURE.md`,
`plan/AGENTS.md`, and the current manifests and workflows before starting.

## Owned files

`README.md`, `CHANGELOG.md`, `docs/security.md`, `docs/operations.md` (only if a
finding changes operations), Rust, web, `Cargo.toml`, `Cargo.lock`, `bun.lock`, and
test files needed for fixes. Do not edit `plan/` task files or other docs outside
those listed.

## Audit and fixes

- **Cyber audit first:** Before changing code, audit the finished app as a whole:
  - Dependencies: `cargo audit` (or the available equivalent), `bun audit` or lockfile
    review, license check, and unmaintained crates; separate real vulnerabilities
    from accepted advisories and note them.
  - Secrets and auth: session cookies, API tokens, password and setup flows, the new
    full name and email profile, credential encryption, setup code, CSRF/Origin
    checks, rate limits, and secret leakage in errors, logs, runs, SSE, and agent
    sessions.
  - Agent attack surface: prompt injection through knowledge, tool results, and
    channel messages; workflow tool arguments; OpenAI-compatible API auth and body
    limits; Exa search responses; Meta webhook signature and verify-token checks;
    WhatsApp Web session file permissions and QR/session handling; guardrail bypass
    paths; budget accounting races.
  - Public pages and widget: XSS in user, model, and Markdown output; CSP and
    `frame-ancestors`; origin checks; password unlock cookies; rate limits.
  - File uploads: knowledge ZIP parsing, decompression limits, invalid UTF-8, path
    traversal, and resource exhaustion.
  - Network: SSRF rules in HTTP steps, agent tools, and Exa, the localhost default
    bind, security headers, and Docker/systemd hardening.
  - Data and ops: backup/restore with new tables, retention of agent sessions and
    files, and startup recovery.
- **Fix findings:** Fix every real vulnerability and high/medium issue the audit
  finds with tests that reproduce it where possible. For accepted risks or
  unmaintained dependencies, update the accepted list in `docs/security.md` with
  the reason. Do not introduce `unsafe`. Keep all existing tests and checks
  passing; report anything you cannot fix instead of hiding it.
- **Documentation:** Update `docs/security.md` with the audit scope, findings,
  fixes, and accepted risks. Update `docs/operations.md` if retention or backup
  behavior changed.
- **Final README:** Rewrite `README.md` so it accurately presents the finished
  product: workflow automation plus agents, the full feature list (triggers, steps,
  agents with models and fallbacks, tools, knowledge, guardrails, budgets, memory,
  schedules, web chat and widget, OpenAI-compatible API, WhatsApp Cloud, Instagram,
  and WhatsApp Web), quick start, build and run, checks, screenshots, documentation
  links, repository layout (including new crates), stack, requirements, license,
  and honest limitations and untested paths (real Meta accounts, real WhatsApp Web
  pairing, unofficial client risk). Keep it concise, use valid Markdown with
  markdownlint rules, and do not claim anything untested.
- **Changelog:** Add a concise entry for the phase 2 features and the profile
  change to `CHANGELOG.md` under the unreleased/top section in the existing style.

## Acceptance

- The audit is complete, every critical and high finding is fixed with a test or
  accepted in writing with reason, and `docs/security.md` reflects it.
- `just check` and `just e2e` pass after the fixes.
- `README.md` matches the shipped app and docs, every link resolves, headings have
  blank lines around them, and there is no placeholder or outdated feature list.
- `CHANGELOG.md` lists the new features. Everything in the definition of done in
  `plan/README.md` is met.
