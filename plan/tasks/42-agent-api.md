# Task 42: Agent API, sessions, and OpenAI-compatible endpoint

Expose the agent management API, test chat, knowledge uploads, session monitoring, and
the OpenAI-compatible API.

| Field | Value |
| --- | --- |
| Branch | `feat/42-agent-api` |
| Wave | 14 |
| Depends on | 40, 41 |
| Unblocks | 43, 45, 46 |

Read `plan/README.md`, `plan/AGENTS.md` (all of it, especially "Agent shapes", "HTTP
API", "Public routes", and "Streaming chat events"), `plan/ARCHITECTURE.md`, and the
existing server routes, middleware, and tests before starting.

## Owned files

`crates/server/src/routes/agents.rs`, `crates/server/src/routes/mod.rs` (router
merges only), `crates/server/src/routes/openai.rs`, `crates/server/src/agents/**`,
`crates/server/src/state.rs`, `crates/server/src/lib.rs` (exports and wiring only),
`crates/server/src/credential_types.rs`, `crates/server/Cargo.toml`, `Cargo.lock`,
`crates/server/tests/agents/**`

Do not edit web, core, store, ai, knowledge, or other plan files. If a runtime or
store API is missing, report the exact change instead of editing another crate.

## Build

- **Service wiring:** Add an agent service in `crates/server/src/agents/**` that
  builds the runtime from the store, secrets resolver, clock, HTTP client, and an
  `AgentWorkflowRunner` implementation on top of the engine. Provide an agent change
  broadcast (a `tokio::sync::broadcast` or watch) that routes notify on create,
  update, and delete so later channel and schedule services reload. The workflow
  runner runs a published version from the chosen trigger node, waits for the final
  result, and maps failures to short text; it never exposes credentials. Keep the
  service cheap to clone and available from `AppState`.
- **Credential types:** Add `exa`, `whatsapp_cloud`, and `instagram` to
  `credential_types.rs` with every field, required flag, secret flag, and help text
  from `plan/ARCHITECTURE.md` and `plan/AGENTS.md`. Fields such as `access_token`,
  `verify_token`, `app_secret`, and `api_key` are secret; IDs are not. Update
  credential-type tests.
- **Agent CRUD:** Implement every `/api/agents` route in `plan/AGENTS.md`:
  - `GET /api/agents` returns a JSON array of agent details; `POST` creates one from
    `{ name, description?, instructions? }` with default model, memory, guardrails,
    budget, schedule, no channels or tools, slug derived from the name (unique
    suffix on conflict, still validated), and returns the detail.
  - `GET /api/agents/{id}` returns the detail with knowledge metadata and usage.
  - `PUT /api/agents/{id}` replaces the aggregate with the revision check, assigns
    IDs to new channels and tools while keeping existing IDs, deletes removed ones,
    validates everything (slug and tool-name rules, credential existence and type,
    workflow existence and trigger nodes, guardrail and budget ranges, schedule
    syntax when enabled), rejects duplicate channel kinds with issues, increments
    the revision, returns 409 `revision_conflict` with the current revision when
    stale, and returns the updated detail.
  - `DELETE /api/agents/{id}` deletes the agent, its records, and its stored session
    files if any; returns 204.
  - Use 422 with field paths for validation and 404 for missing agents, matching the
    existing error shape. Unknown body fields are rejected by serde.
- **Test chat:** `POST /api/agents/{id}/chat` validates `message` (1 to 4,000
  characters trim) and `session`, runs a turn through the runtime, and streams the
  events in `plan/AGENTS.md` as `text/event-stream` with `Cache-Control: no-cache`
  and no buffering. The session uses channel `test` and key `test:{value}` when the
  request gives a value (prefix only if it does not already start with `test:`) or a
  new UUID. Client disconnect cancels the turn. Errors before the stream starts use
  the normal JSON error shape; mid-stream errors are an `error` event.
- **Sessions:** `GET /api/agents/{id}/sessions` with optional `channel`, `limit`
  (default 50, max 200), and `offset`, returning `{ sessions, total }` with
  `SessionView` rows ordered by last activity; `GET /api/agents/{id}/sessions/{sid}`
  returns `{ session, messages }` with ordered `MessageView` rows; `DELETE` removes
  the session and its messages.
- **Knowledge:** `GET` lists `KnowledgeFileMeta`; `POST` decodes `content_base64`
  (reject invalid base64), enforces extension, 2 MiB file size, 20 files, and 20 MiB
  total with 422 messages, converts through `ironpipe-knowledge`, chunks, stores
  the Markdown and chunks/FTS, and returns metadata. `GET
  /api/agents/{id}/knowledge/{file_id}` returns `{ meta, markdown }`; `DELETE`
  removes the file and its chunks.
- **OpenAI-compatible routes:** Add unauthenticated-by-cookie routes `/v1/{slug}/models`
  and `/v1/{slug}/chat/completions` that require `Authorization: Bearer <API token>`
  validated with the existing API-token store and hashing (constant-time compare,
  no cookie acceptance; 401 OpenAI-style error when missing or wrong). Return 404
  when the agent does not exist or its `api` channel is disabled/unset. Enforce a
  1 MiB body limit and 60 requests/minute per token. Validate messages (at least one
  user message, roles `system`, `user`, `assistant`; content text; unknown fields
  rejected with OpenAI error shape), build explicit history as documented, run the
  turn using session key `api:{user}` or `api:default` under channel `api`, and
  return the exact non-streaming JSON or streaming chunks and `[DONE]` described in
  `plan/AGENTS.md`, including usage totals and a `finish_reason`. Client disconnect
  cancels the turn. Runtime errors map to JSON error bodies (`message`, `type`,
  `code`) with useful statuses.
- **Tests:** Integration tests with the real server state, temp data directory, and
  a local mock AI server with an encrypted `ai` credential. Cover CRUD defaults,
  validation issue paths, stale revision, duplicate slug, delete cascade, session
  upload and search, knowledge format conversion through the route, limits, session
  list/detail/delete, test chat SSE ordering and errors, OpenAI auth failures, JSON
  and streaming responses, message/history mapping, channel disabled, rate limits,
  and no secrets in responses or logs. Use a fake `AgentWorkflowRunner` where the
  engine is not exercised; add one real workflow-tool test if practical.

## Acceptance

- Every route and shape in `plan/AGENTS.md` HTTP API and public OpenAI routes is
  implemented with the documented status codes, errors, SSE events, and limits.
- Credential types list includes the three new types with correct fields and
  secrets are never returned.
- Existing server routes and tests still pass; no other crate is modified.
- `cargo test` for the server crate, Clippy with warnings as errors, and `just check`
  pass. Everything in the definition of done in `plan/README.md` is met.
