# Security review and threat model

This document is the security review for ironpipe 0.1.0 (task 31). It covers the
threat model, the findings and their outcomes, the dependency audit, the fuzz
targets, and the tests that keep each rule enforced.

## Scope and assets

ironpipe is a self-hosted workflow automation server for one owner. The main
assets are:

- The owner account: Argon2id password hash, browser sessions, and API tokens.
- Stored credentials: encrypted at rest with XChaCha20-Poly1305 under the key in
  `IRONPIPE_KEY` or the `0600` key file.
- Workflows, their versions, and run history (item data, step inputs and
  outputs, logs, errors).
- Pending waits and approvals: single-use resume links, stored hashed.
- The data directory: SQLite database, WAL sidecars, key file, and backups.
- Public endpoints: webhooks, forms, chats, and resume pages.
- Outbound requests made by steps (`action.http`, AI providers, Telegram) and
  AI model output rendered to users.

Out of scope for this review: a compromised host or same-user attacker reading
process memory or the data directory, a malicious owner (the owner already has
full control of workflows, credentials, and data), and physical attacks on the
server.

## Trust boundaries and actors

| Actor | Can reach | Trust |
| --- | --- | --- |
| Anonymous internet client | `/healthz`, `/api/setup`, `/api/login`, `/hook/*`, `/form/*`, `/chat/*`, `/resume/*` | Untrusted input and traffic |
| Public visitor | A single form, chat, or resume link they were given | Untrusted input on that capability |
| Cross-site web page | Browser requests to the server, with the owner's cookies if the browser sends them | Untrusted; blocked by `SameSite`, `Origin`, and JSON-only APIs |
| Workflow author (owner) | The authenticated API, editor, workflows, scripts | Trusted to configure workflows, but mistakes must not leak credentials |
| Imported workflow file / pasted cURL | Workflow parameters and scripts | Untrusted data: parsed with strict schemas, validated before publish, never executed on parse |
| Workflow scripts | QuickJS sandbox with `$json` and friends | Untrusted code: no network, file, process, or module access |
| Webhook and form input, chat messages, AI output | Step inputs and public pages | Untrusted data: escaped on output and never sent to a shell |
| Dependency supply chain | Build and runtime | Reviewed through `cargo audit` and license checks |

## Threat model by area

### Owner session and authentication

- **Threats:** password guessing, session fixation, token theft through script
  access, CSRF, cross-site login/setup, cookie leakage over HTTP, and token
  recovery from the database.
- **Controls:** Argon2id password hashes; 32-byte random session and API tokens
  stored only as SHA-256 hashes; session cookies are `HttpOnly`, `SameSite=Lax`,
  `Path=/`, and `Secure` when `public_url` is HTTPS; `Origin` must match
  `public_url` for cookie-authenticated state changes and for public login and
  setup when a browser sends one; login, password change, and setup code checks
  are rate limited before expensive work; a new session is created on login; a
  password change revokes every other session; cookies are never printed in
  responses or logs.
- **Tests:** `tests/security/auth.rs` covers public `Origin` enforcement, cookie
  attributes, unsafe cookie methods, guessed tokens, login failures, setup code
  rate limits, and the loopback default. `tests/base/` covers login, logout,
  session expiry, password change, and token lifecycle.

### Public pages

- **Threats:** cross-site scripting from workflow, form, chat, approval, or
  branding text; clickjacking; token leakage through `Referer`; cache leakage;
  open redirects; framing by arbitrary sites.
- **Controls:** every rendered value is HTML-escaped; public pages use a strict
  CSP (`default-src 'none'` for plain pages, `script-src 'self'` for chat);
  `frame-ancestors 'none'` unless a chat explicitly allows embed origins;
  `Referrer-Policy: no-referrer`, `X-Content-Type-Options: nosniff`, and
  `Content-Security-Policy` on every response; `Cache-Control: no-store` on
  pages; form and Respond ending URLs reject non-HTTP schemes, protocol-relative
  targets, backslashes, and control characters.
- **Tests:** `tests/security/injection.rs`, `tests/security/redirects.rs`, and
  the `tests/pages/` suite.

### Webhooks and other public triggers

- **Threats:** unauthenticated trigger execution where authentication is
  configured, secret leakage in echoed request data or response headers, replay
  or CORS mistakes, path confusion, slow requests, and request floods.
- **Controls:** triggers match only active published versions by exact kind,
  method, and path; authentication supports Basic, header token, and HMAC-SHA256
  with constant-time comparisons; credential headers, `Authorization`, and
  `Cookie` are removed from workflow items; header and redirect responses cannot
  set cookies, override `Location`, or inject CRLF; public routes have body
  limits, per-client rate limits, and an HTTP timeout; CORS answers preflight
  only for configured origins.
- **Tests:** `tests/security/resource.rs`, `tests/security/injection.rs`,
  `tests/security/auth.rs`, and the `tests/hooks/` suite.

### Scripts, expressions, and templates

- **Threats:** sandbox escape to the host, infinite loops or heavy allocations,
  huge outputs and logs, prototype pollution, and template parser denial of
  service.
- **Controls:** QuickJS contexts are built without std, os, modules, or network
  bindings; the scope contains only plain JSON data; evaluation has a 250 ms /
  16 MB / 1 MB expression budget and a 10 s / 64 MB / 10 MB script budget; the
  result converter enforces depth, cycle, size, deadline, and cancellation
  checks; template parsing is iterative and handles nested template literals
  without regexes; unresponsive workers are retired with a bounded pool; the
  template and workflow parsers are fuzzed.
- **Tests:** `tests/security/injection.rs` (global access checks),
  `tests/security/resource.rs` (timeouts, memory, output, recursion), and the
  `crates/script` suite (`sandbox_blocks_files_network_process_and_modules`,
  `infinite_loop_regex_and_promise_jobs_timeout_and_recover`,
  `memory_recursion_and_output_limits_recover`,
  `uninterruptible_native_loop_times_out_and_pool_recovers`).

### Secrets and credentials

- **Threats:** plaintext credentials in the database, logs, run data, exports,
  backups, or error messages; ciphertext swaps; weak file permissions; key
  exposure.
- **Controls:** credential fields are encrypted with XChaCha20-Poly1305 using a
  random 24-byte nonce and AAD bound to the credential ID; the key comes from
  `IRONPIPE_KEY` or a `0600` key file, with a stored key check; the data
  directory, database, WAL sidecars, key, and backups are restricted to the
  owner; the engine learns credential values when a step reads a credential and
  redacts them from saved inputs, outputs, logs, errors, streamed text, trigger
  responses, and run results; credential APIs return metadata and field names
  only; connection-test messages redact credential values; exports reference
  credentials by ID only.
- **Tests:** `tests/security/secrets.rs` scans the SQLite database, WAL files,
  logs, exports, and backups for known sentinel values, API tokens, session
  cookies, and the owner password; `tests/security/private_network.rs` checks
  redaction of an echoed bearer token; `tests/engine/tests/execution/redaction.rs`
  covers the redaction variants.

### Imported workflows and cURL

- **Threats:** unknown fields or bad shapes crashing or bypassing validation,
  workflows smuggling secrets, trigger path collisions, and cURL commands
  carrying credentials or invoking files.
- **Controls:** workflow JSON rejects unknown fields with a JSON path; import
  parses and validates the shape, replaces conflicting trigger paths, and can
  never contain credential values because credentials are referenced by ID and
  imported files only carry parameters; cURL import never runs a shell, refuses
  `-u`, cookies, `--oauth2-bearer`, `--insecure`, proxies, multipart bodies,
  file reads (`@file`), and credential headers, and its errors do not echo
  secret values. The workflow parser and cURL parser are fuzzed.
- **Tests:** `tests/security/injection.rs`, `tests/security/traversal.rs`, and
  `tests/workflows/files.rs`.

### AI output and model providers

- **Threats:** prompt injection causing data exfiltration or unintended actions,
  model output rendered as HTML or JavaScript, credentials sent to the wrong
  origin, SSRF through a configured provider URL, and secrets in provider error
  text.
- **Controls:** AI output is untrusted text: public pages and chat history
  escape it, the chat stream escapes JSON for SSE, and the chat client writes
  with `textContent`; AI steps have no tools, so prompt injection cannot call
  internal APIs beyond the configured provider endpoint; provider requests use
  the shared HTTP client and honor `http.block_private_networks`; provider
  error messages are redacted before returning or logging; credentials are not
  sent again when a redirect changes origin.
- **Tests:** `tests/security/private_network.rs`, `tests/security/secrets.rs`,
  `tests/security/injection.rs`, `tests/pages/chat.rs`, and
  `tests/config/credentials.rs`.

## Architecture security rules and coverage

| Rule from `plan/ARCHITECTURE.md` | Coverage |
| --- | --- |
| XChaCha20-Poly1305 secrets; key from `IRONPIPE_KEY` or `0600` file | `tests/base/secrets.rs`, `tests/security/secrets.rs` |
| Responses, logs, run data, and exports never contain credential values; engine redacts | `tests/security/secrets.rs`, `tests/security/private_network.rs`, `tests/config/credentials.rs`, `tests/engine/tests/execution/redaction.rs` |
| Argon2id passwords; session and API tokens stored hashed | `tests/security/secrets.rs`, `tests/security/auth.rs`, `tests/base/auth.rs` |
| Cookies are `HttpOnly`, `SameSite=Lax`, `Secure` on HTTPS | `tests/security/auth.rs` |
| Public routes have body limits, timeouts, and rate limits | `tests/security/resource.rs`, `tests/security/auth.rs` |
| Public text is escaped; strict CSP | `tests/security/injection.rs`, `tests/pages/` |
| Server listens on `127.0.0.1` by default | `tests/security/auth.rs` |
| `http.block_private_networks` blocks internal addresses | `tests/security/private_network.rs`, `tests/security/redirects.rs` |

## Findings

No critical or high findings remain open. No critical or high findings were
found. The fixed findings and the accepted findings are listed below.

### Finding F-01: public login and setup accepted foreign Origin headers

- **Severity:** Medium.
- **Area:** owner session, public pages.
- **Problem:** `POST /api/setup` and `POST /api/login` are deliberately public
  and state changing. `require_auth` skipped the `Origin` check for public API
  routes. A cross-site JSON request needs a CORS preflight, which this server
  does not grant, so ordinary CSRF was blocked by the JSON content type.
  However, a DNS-rebinding page served from an attacker domain could talk to
  `127.0.0.1` as a same-origin JSON client and call setup before the owner
  registered, taking over the instance.
- **Reproduction:** start an unconfigured server on loopback, then send
  `POST /api/setup` with `Origin: http://evil.example` and JSON containing a
  password and timezone. Before the fix it returned 200 and created the owner.
- **Fix:** `crates/server/src/middleware.rs` now requires a matching `Origin`
  when a public state-changing API route carries an `Origin` header, while
  still allowing non-browser clients without one.
- **Regression test:** `tests/security/auth.rs::public_state_changing_routes_reject_foreign_origins`.

### Finding F-02: public webhook routes had no request timeout

- **Severity:** Medium.
- **Area:** webhooks, public routes, resource exhaustion.
- **Problem:** forms and resume pages had a 65-second HTTP timeout and chat
  wrapped its handlers, but the public `/hook/*` and `/hook-test/*` routes had
  only a body size limit and rate limits. A client could open many connections
  and stall while sending a body, or hold reaction wait responses, without the
  architecture rule that public routes have timeouts.
- **Reproduction:** send a request whose body stream never completes to
  `POST /hook/x`; before the fix it stayed pending indefinitely.
- **Fix:** `crates/server/src/routes/hooks.rs` wraps its routes and the listen
  API in `TimeoutLayer` with a 65-second timeout, matching forms and resume.
- **Regression test:** `tests/security/resource.rs::public_webhook_requests_time_out_on_a_stalled_body`.

### Finding F-03: webhook rate-limit table could grow without bound

- **Severity:** Low.
- **Area:** webhooks, resource exhaustion.
- **Problem:** the in-memory rate-limit map in `hooks.rs` pruned expired
  entries only when it already held more than 4096 buckets, and did not drop
  fresh buckets. Many distinct client addresses (or paths) inside one window
  could grow the map without limit, unlike the bounded form/chat table.
- **Reproduction:** send 60 requests from one address to a webhook to fill its
  bucket, then send requests from more than 4096 distinct addresses in the same
  window. Before the fix the old address was still remembered and the map kept
  every fresh bucket.
- **Fix:** `crates/server/src/routes/hooks.rs` caps the table at 4096 buckets:
  prune expired buckets, then clear it if it is still over the cap.
- **Regression test:** `tests/security/resource.rs::webhook_rate_limit_table_stays_bounded_across_clients`.

### Finding A-01: unmaintained `chrono` and `chrono-tz` advisories

- **Severity:** Informational / Low.
- **Area:** dependencies.
- **Problem:** `cargo audit` reports two unmaintained warnings with no
  vulnerability: `RUSTSEC-2026-0543` for `chrono` 0.4.46 and
  `RUSTSEC-2026-0555` for `chrono-tz` 0.10.4. Both are warnings, not
  vulnerabilities, and cargo audit passes with no vulnerabilities.
**Reproduction:** run `cargo audit` on the locked workspace; it lists those two
unmaintained advisories and no vulnerabilities.

- **Reason for accepting:** no fixed upgrade exists; `croner` builds on
  `chrono`, and timezone parsing/formatting is used throughout the app and its
  stored format. Migrating to a maintained crate such as `jiff` is a cross-crate
  change outside task 31's owned files. The project decision to keep dates on
  `chrono` stands until a planned migration.
- **Follow-up:** revisit on the next release and track the advisory database;
  no credential, auth, or parsing path depends on the warnings being benign.

### Finding A-02: short credential values are intentionally not redacted

- **Severity:** Low.
- **Area:** secrets, run data.
- **Problem:** the engine documents that credential values shorter than six
  characters (and blank values) are not redacted, and that encoded forms such
  as the Base64 text of a Basic `Authorization` header are not recognized.
**Reproduction:** store a credential whose value is five characters and echo
it through a step; the saved run data keeps it unchanged, while a six-character
value is replaced with `[redacted]` by `tests/engine/tests/execution/redaction.rs`.

- **Reason for accepting:** redacting very short values would corrupt unrelated
  run data and hide nothing useful, because such values cannot protect an
  account alone. Credentials should be long random tokens. The limitation is
  documented in `crates/engine/src/context.rs` and in this threat model, and
  responses still never return credential metadata values.

### Finding A-03: pending resume links appear in owner-visible step logs

- **Severity:** Low.
- **Area:** resume links, backups.
- **Problem:** the engine writes the full resume URL to the step log so the
  owner can open or resend an approval link from run history. The suspensions
  table itself stores only the hash. A database backup or run export copied off
  the machine therefore contains active resume URLs in logs, alongside the
  encrypted credentials and the key if `--include-key` was used.
**Reproduction:** start an approval workflow and read its run detail through
`GET /api/runs/{id}`; the approval step log contains the full `/resume/{token}`
link, while the suspensions table stores only its hash.

- **Reason for accepting:** this is an intentional owner workflow. Run history
  is owner-only (cookie or bearer auth), links work once, links expire with the
  wait or approval timeout, and unknown or used tokens reveal nothing. Backups
  must be protected as sensitive data; the operations guide already says so.

### Finding A-04: long-lived connections have no global connection cap

- **Severity:** Low.
- **Area:** public routes, resource exhaustion.
- **Problem:** chat event streams and waiting webhook responses can hold a
  connection for up to the wait limit, and there is no global cap on concurrent
  connections beyond the OS and reverse-proxy limits.
**Reproduction:** open many `/chat/{path}/events` streams or stalled webhook
requests at once from many addresses; each connection is bounded in time and
per-client rate but there is no global cap.

- **Reason for accepting:** public routes have per-client rate limits, request
  timeouts, and 30-second wait limits, which bound what one client can do. A
  single-owner self-hosted deployment is expected to sit behind a reverse
  proxy or a network firewall; a global connection budget is a deployment and
  performance concern outside this task. The 30-second waits and event streams
  remain observable and rate limited.

### Finding A-05: private network blocking is opt-in

- **Severity:** Low.
- **Area:** outbound requests, AI providers.
- **Problem:** `http.block_private_networks` defaults to false so local
  services such as Ollama work out of the box. A workflow that calls an
  arbitrary URL can reach loopback and private networks unless the owner turns
  the setting on.
**Reproduction:** with default configuration, an HTTP step can reach a local
address; with `http.block_private_networks = true`,
`tests/security/private_network.rs` shows the same address is blocked before
connecting.

- **Reason for accepting:** the architecture documents this default and the
  reason. The control exists, applies to every HTTP client call including
  credential tests and AI providers, blocks literal addresses before
  connecting, filters DNS answers, rechecks every redirect hop, and drops
  credentials on cross-origin redirects. Owners who do not need local model
  servers should enable it; this is documented in the configuration section.

### Finding A-06: password rate limiting is per client address

- **Severity:** Low.
- **Area:** owner session.
- **Problem:** failed login attempts are tracked in memory per client address,
  so the limit resets on restart and a distributed set of addresses can make
  more attempts. Argon2id hashing is the per-attempt cost.
**Reproduction:** send wrong passwords from different addresses, or restart
the server, and observe that the per-address attempt window resets.

- **Reason for accepting:** the account is a single local owner, passwords have
  a minimum length, each attempt is rate limited to 5 per minute per address
  before hashing, and arming a global lockout would let an attacker deny the
  owner access. Failed-attempt state is bounded and cleared on success.

### Finding A-07: public JSON responses rely on content type

- **Severity:** Informational.
- **Area:** public pages, webhooks.
- **Problem:** webhook responses configured as JSON or last-step output are
  served as JSON and public pages are served as HTML. A mistaken content type
  could invite browser sniffing.
**Reproduction:** send an invalid webhook body and observe a JSON error with
`Content-Type: application/json` and `X-Content-Type-Options: nosniff`.

- **Reason for accepting:** every response carries `X-Content-Type-Options:
  nosniff` and a CSP, and Respond steps validate header names and values. JSON
  is escaped by `serde_json`; public HTML always goes through `escape`.

### Finding A-08: transitive MPL-2.0 dependency `option-ext`

- **Severity:** Informational.
- **Area:** dependencies, licenses.
- **Problem:** `option-ext` 0.2.0 is MPL-2.0 and is pulled in by
  `directories -> dirs-sys`. MPL-2.0 is file-level copyleft, not a strong
  copyleft license, and the crate is used unmodified.
**Reproduction:** run `cargo tree -i option-ext`; it is reached through
`directories -> dirs-sys` on every platform build.

- **Reason for accepting:** its license permits use in MIT/Apache-2.0
  distributed software as long as MPL files themselves remain available under
  MPL-2.0 on modification. No modified copy or static linking restriction
  applies to the rest of the project. Every other dependency is permissive;
  there are no GPL-only crates. A `deny.toml` allow list is proposed in the
  dependency section.

## Dependency audit

Commands run on 2026-12-25 with the workspace `Cargo.lock`:

```bash
cargo audit
cargo deny check advisories bans sources
cargo deny check licenses   # no deny.toml exists yet, so it uses default deny
cargo metadata --format-version 1 --locked
```

### Advisories and vulnerabilities

- `cargo audit`: 455 crate dependencies scanned; **0 vulnerabilities**; 2
  allowed warnings, both unmaintained notices: `chrono 0.4.46`
  (`RUSTSEC-2026-0543`) and `chrono-tz 0.10.4` (`RUSTSEC-2026-0555`). See
  Finding A-01.
- No new dependencies were added. The root `Cargo.lock` did not change. The
  fuzz workspace has its own manifest under the workspace-excluded `fuzz/`
  directory, using the already declared crates plus `libfuzzer-sys` for fuzzing
  only.

### Licenses

`cargo deny check licenses` needs a project policy file; without one it rejects
every license not explicitly allowed. The explicit license review of all 455
locked packages found:

| License family | Packages | Notes |
| --- | --- | --- |
| MIT and/or Apache-2.0 (including combinations with Unicode-3.0, BSD, ISC, Unlicense, Zlib, 0BSD, MIT-0, CC0, or LGPL options) | 428 | Permissive option exists in every case; compatible with MIT OR Apache-2.0 |
| Unicode-3.0 | 18 | Permissive data/table license |
| BSD-3-Clause | 3 | Permissive |
| Zlib | 2 | Permissive |
| ISC | 2 | Permissive |
| CDLA-Permissive-2.0 | 1 | `webpki-root-certs` root data; permissive |
| MPL-2.0 | 1 | `option-ext` transitive; see Finding A-08 |

No crate is GPL-only, AGPL, or SSPL. A proposed `deny.toml` (not added here
because it is outside task 31's owned files) would allow `MIT`, `Apache-2.0`,
`BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `0BSD`, `MIT-0`,
`Unicode-3.0`, `CDLA-Permissive-2.0`, `Unlicense`, and `MPL-2.0`, and deny
copyleft-only or unknown licenses.

### Sources and bans

`cargo deny check bans` and `sources` pass; there are no wildcard version
requirements in the workspace, no duplicate-version bans configured, and all
packages come from crates.io.

## Fuzzing

The fuzz targets live under `fuzz/` in cargo-fuzz layout and are excluded from
the main workspace:

| Target | Inputs | Code exercised |
| --- | --- | --- |
| `workflow_parse` | UTF-8 JSON | `Workflow::from_json`, `Value` + `from_value`, semantic validation, round-trip serialization |
| `template_parse` | UTF-8 text | Hand-written `{{ }}` template parser, including string, regex, comment, and nested template literals |
| `curl_parse` | UTF-8 text | cURL command tokenizer and parameter builder |
| `webhook_body` | One selector byte plus body | Public webhook JSON, form, and text body parsing for every supported content type |

Each target aims for no panics, no infinite loops, and bounded memory. The
fuzz smoke job in `.github/workflows/ci.yml` installs nightly and cargo-fuzz,
then runs every target for a fixed 20 seconds with a 120-second outer timeout
and a 5-second per-input timeout; failures upload `fuzz/artifacts`.

`cargo-fuzz` and a nightly toolchain were not installed on the review machine,
so actual libFuzzer runs were not possible locally. All four targets were type
checked together with `cargo check --manifest-path fuzz/Cargo.toml
--all-targets` using the committed `fuzz/Cargo.lock` (passed), and the CI job is
the authoritative short fuzz run.

## Verification

The security suite lives in `crates/server/tests/security/` and uses real HTTP
requests through the Axum router with the real SQLite or in-memory store:

- `auth.rs`: public Origin checks, cookie flags, unsafe method Origin checks,
  guessed tokens, setup code rate limiting, resume unknown-token behavior,
  loopback default.
- `injection.rs`: SQL injection in filters and search, XSS in public pages,
  webhook header/Cookie injection, import validation errors, sandbox globals.
- `traversal.rs`: embedded asset traversal, trigger path validation, malformed
  identifiers, public route traversal.
- `redirects.rs`: HTTP redirect scheme/userinfo/loop handling, credential
  dropping across origins, form ending URL validation, Respond redirect
  validation and header precedence.
- `private_network.rs`: blocking loopback/private/embedded IPv4-mapped addresses
  before connecting, AI credential checks honoring the setting, and default
  local access with redaction.
- `secrets.rs`: database, WAL, logs, exports, and backups scanned for known
  secrets, tokens, cookies, and the owner password; Argon2id hash present.
- `races.rs`: concurrent setup, concurrent single-use resume submissions, and
  concurrent test hook listener claims.
- `resource.rs`: body limits everywhere, webhook/form rate limits and recovery,
  bounded webhook rate table, stalled webhook body timeout, expression and
  script timeout/memory/output/recursion limits.

Review-run results with `CARGO_BUILD_JOBS=2`:

- `cargo test -p ironpipe-server --locked`: 309 tests passed across 13 targets,
  including the 32 tests in `tests/security/`.
- `cargo test -p ironpipe-script --locked`: 18 tests passed.
- `cargo clippy -p ironpipe-server -p ironpipe-script --all-targets
  --all-features --locked -- -D warnings`: passed.
- `cargo fmt --all --check`: passed.
- `cargo check --manifest-path fuzz/Cargo.toml --all-targets`: passed.
- `cargo audit`: 0 vulnerabilities, 2 unmaintained warnings (A-01).

## Open items and residual risk

- No critical or high findings are open.
- Findings A-01 through A-08 are accepted with the reasons above; A-01 is
  revisited on each release through `cargo audit`.
- The `fuzz` CI job and a proposed `deny.toml` live outside the strictly owned
  task paths; the job was added as a small documented CI change and the
  `deny.toml` content is described here for the orchestrator to adopt.
- Small doc-hidden fuzz entry points were added to expose the private template
  and webhook body parsers to the fuzz workspace; they are not part of the
  application API and have doc comments.
- Deployment guidance remains in `docs/operations.md`: bind behind TLS or a
  reverse proxy, keep the data directory private, enable
  `http.block_private_networks` when local model servers are not needed, and
  protect backups that include the key.
