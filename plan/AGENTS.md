# ironpipe agents

Phase 2 adds first-class AI agents to ironpipe. An agent is a configured assistant
that can chat through web pages, an OpenAI-compatible API, WhatsApp, and Instagram,
call workflows as tools, search the web, use knowledge files, remember sessions,
apply guardrails, follow a budget, and run on a schedule. This file is the contract
for the phase 2 tasks, like `ARCHITECTURE.md` is for phase 1.

## Agent scope

An agent has:

- A name, slug, description, and system instructions.
- A model selection with ordered fallbacks. Each choice is an `ai` credential
  (any OpenAI-compatible provider) and a model name.
- Memory that includes earlier messages of the session when enabled.
- Knowledge files (Markdown, text, Word, CSV, and Excel) converted to Markdown,
  chunked, and retrieved for each turn.
- Tools: workflows the agent may call, plus `web_search` when enabled with Exa.
- Guardrails for input and output: blocked keywords, jailbreak detection, NSFW
  words, PII redaction, secret-key redaction, topical alignment, URL control, and
  input length.
- A token budget per UTC day and per UTC month.
- Channels: web chat page and widget, OpenAI-compatible API, WhatsApp Cloud API,
  Instagram Messaging, and WhatsApp Web (QR pairing).
- An optional five-field cron schedule that runs the agent with a prompt.
- Sessions and messages visible in the editor for monitoring.

Agents are separate from workflows in phase 2. An agent tool can start a published
workflow and read its result; workflows do not contain agents.

## Agent shapes

All agent objects travel as JSON with these shapes. Unknown fields are rejected.

### Agent record

| Field | Type | Rules |
| --- | --- | --- |
| `id` | UUIDv7 text | Server-generated |
| `name` | string | 1 to 120 characters after trim |
| `slug` | string | `[a-z0-9][a-z0-9-]{0,63}`, unique across agents |
| `description` | string | Up to 2,000 characters |
| `instructions` | string | Up to 50,000 characters; the system prompt |
| `model` | `AgentModel` | See below |
| `memory` | `AgentMemory` | See below |
| `web_search` | `AgentWebSearch` | See below |
| `guardrails` | `AgentGuardrails` | See below |
| `budget` | `AgentBudget` | See below |
| `schedule` | `AgentSchedule` | See below |
| `channels` | array of `AgentChannel` | One per kind at most |
| `tools` | array of `AgentTool` | Names unique within the agent |
| `revision` | integer | Starts at 1; every successful update adds 1 |
| `created_at`, `updated_at` | RFC 3339 UTC | Server-set |

`GET` and `PUT /api/agents/{id}` also return `knowledge` (file metadata, never
chunks) and `usage`: `{ "today": UsageBucket, "month": UsageBucket }`, where
`UsageBucket` is `{ "tokens_in": u64, "tokens_out": u64, "requests": u64 }`.
List endpoints return JSON arrays, like `/api/credentials`.

| View | Shape |
| --- | --- |
| `KnowledgeFileMeta` | `{ "id", "name", "filename", "format", "size_bytes", "created_at" }` |
| `SessionView` | `{ "id", "channel", "session_key", "title", "external_user", "message_count", "tokens_in", "tokens_out", "created_at", "updated_at" }` |
| `MessageView` | `{ "id", "role", "content", "tool_calls", "tool_call_id", "name", "model", "tokens_in", "tokens_out", "error", "created_at" }` |

### Model configuration

```json
{
  "primary": { "credential_id": "uuid-or-null", "model": "gpt-4o-mini" },
  "fallbacks": [
    { "credential_id": "uuid", "model": "llama3.2" }
  ],
  "temperature": 0.7,
  "max_output_tokens": null
}
```

- `primary` is `null` until the owner picks a model. Chat requests fail with a clear
  validation error while it is null.
- `fallbacks` has at most 5 entries, tried in order after the primary.
- Each `credential_id` must be an existing `ai` credential when non-empty, and
  `model` is 1 to 200 characters.
- `temperature` is 0 to 2, default 0.7. `max_output_tokens` is 1 to 200,000 or
  `null`.

### Memory and history

```json
{ "enabled": true, "limit": 20 }
```

- `limit` is 0 to 200, default 20.
- When `enabled`, a turn includes the last `limit` stored messages of the session
  before the new input. When disabled, the turn starts from the new input only.
- Messages are always stored for monitoring, whether memory is enabled or not.

### Web search

```json
{ "enabled": false, "credential_id": null, "max_results": 5 }
```

- When enabled, `credential_id` must be an `exa` credential, and the model receives
  a `web_search` tool with one string argument `query`.
- `max_results` is 1 to 10, default 5.
- The tool calls Exa at `POST {base}/search` with header `x-api-key` and JSON body
  `{ "query", "numResults", "contents": { "text": { "maxCharacters": 4000 } } }`.
  The contents request asks Exa for page text, which a body with only `query` and
  `numResults` usually leaves empty. The base defaults to `https://api.exa.ai`;
  tests set the `exa.api_base` setting or `IRONPIPE_EXA_API_BASE`.
- Results become a JSON tool message with an array of
  `{ "title", "url", "text" }`, with text truncated so one result stays under
  4,000 characters. Exa errors become a tool error message, not a model failure.

### Tools

```json
{
  "id": "uuid",
  "kind": "workflow",
  "name": "lookup_order",
  "description": "Finds an order by its number.",
  "workflow_id": "uuid",
  "trigger_node": null,
  "parameters": { "type": "object", "properties": { "order": { "type": "string" } } },
  "enabled": true
}
```

- `kind` is `workflow`. `name` matches `[a-z][a-z0-9_-]{0,63}` and is unique in
  the agent, also after case folding.
- `workflow_id` must exist. `trigger_node` is `null` or a trigger node in the
  workflow's published version.
- `parameters` is a JSON Schema object for the tool arguments. Default:
  `{ "type": "object", "properties": {}, "additionalProperties": true }`.
- When the model calls a workflow tool, the runtime starts the workflow's
  published version with one input item `{ "json": <arguments object> }` in
  `RunMode::Published`. The trigger node is `trigger_node` when set, else the
  first `trigger.manual` node, else the first `trigger.workflow_call` node, else
  the first trigger node in the definition.
- If the workflow has no published version, has no trigger, or fails, the tool
  returns an error text to the model. A successful tool result is the JSON array of
  the run's last output items (`output` from `RunResult`), truncated to 32 KiB.
- A tool call waits at most 120 seconds for the workflow. Waiting runs that need
  approval time out the tool call with an error message.
- Disabled tools are hidden from the model.

### Guardrails

```json
{
  "block_message": "Sorry, I cannot help with that request.",
  "input": {
    "blocked_keywords": { "enabled": false, "words": [], "action": "block" },
    "jailbreak": { "enabled": false },
    "nsfw": { "enabled": false, "words": [] },
    "pii": { "enabled": false, "action": "redact" },
    "secrets": { "enabled": false, "action": "redact" },
    "topical_alignment": { "enabled": false, "topics": [] },
    "url_control": { "enabled": false, "mode": "deny", "domains": [] },
    "max_chars": 0
  },
  "output": {
    "blocked_keywords": { "enabled": false, "words": [], "action": "block" },
    "jailbreak": { "enabled": false },
    "nsfw": { "enabled": false, "words": [] },
    "pii": { "enabled": false, "action": "redact" },
    "secrets": { "enabled": false, "action": "redact" },
    "topical_alignment": { "enabled": false, "topics": [] },
    "url_control": { "enabled": false, "mode": "deny", "domains": [] },
    "max_chars": 0
  }
}
```

The input set runs before the first model call; the output set runs on the final
assistant text before it is stored or sent. The defaults above apply to every
missing field. `block_message` defaults to the sentence shown and is limited to
500 characters.

| Rule | Fields | Behavior |
| --- | --- | --- |
| `blocked_keywords` | `words` (up to 100 entries, each 1 to 200 chars), `action` `block` or `redact` | Case-insensitive substring match. Block a turn, or replace matches with `[redacted]`. |
| `jailbreak` | none | Matches known prompt-injection phrases such as "ignore previous instructions", "reveal your system prompt", "you are now DAN", "disable your safety". Always blocks. |
| `nsfw` | `words` (custom additions, up to 100) | Case-insensitive substring match against the custom list plus a built-in base list. Always blocks. |
| `pii` | `action` `redact` or `block` | Finds email addresses, credit-card numbers that pass Luhn, US SSN-like numbers, and phone numbers with 7 to 15 digits. Redacts with `[redacted]` or blocks. |
| `secrets` | `action` `redact` or `block` | Finds common API-key shapes (`sk-`, `AKIA`, `ghp_`, `xoxb-`, `AIza`) and PEM private-key blocks. |
| `topical_alignment` | `topics` (up to 20 non-empty strings, each up to 200 chars) | Input only. Uses the agent's model selection with a short classifier prompt asking whether the message fits the topics and expects `yes` or `no`. A missing `no`/`yes` or a provider error does not block; only an explicit `no` blocks. Classification usage counts toward the budget. |
| `url_control` | `mode` `allow` or `deny`, `domains` (host names in lowercase, up to 100) | Extracts `http` and `https` URLs. `allow` blocks any URL whose host is not a listed domain or its subdomain. `deny` blocks any URL whose host is listed or a subdomain. |
| `max_chars` | number 0 to 50,000 | 0 disables it. Input over the limit blocks with a message asking for a shorter input. |

A blocked input or output ends the turn with the `block_message` as the assistant
message. Guardrail blocks never call tools. Guardrail checks do not log matched
secret values. Output from tool calls is the model's input, not the final output,
so the input guardrails are not re-run on tool results; the output guardrails run
on the final text only.

### Budget

```json
{ "enabled": false, "daily_tokens": null, "monthly_tokens": null, "block_message": null }
```

- Limits are positive integers or `null` (no limit for that window).
- Usage is counted per UTC day in `agent_usage`: `tokens_in`, `tokens_out`, and
  `requests`. Month usage sums the days of the current UTC month.
- Before every model call (including topical-alignment calls and tool-loop
  continuations), if today's or this month's total tokens (`tokens_in + tokens_out`)
  is greater than or equal to an enabled limit, the turn stops with
  `block_message` or a default budget message and makes no model call.
- Tokens come from the provider's `usage` when present; otherwise count input and
  output by `ceil(characters / 4)`. Every model response adds its usage
  immediately, so concurrent sessions share the same limit.
- A blocked turn still stores the user and assistant messages so the monitor shows
  what happened.

### Schedule

```json
{ "enabled": false, "cron": "0 9 * * *", "prompt": "Send the morning summary." }
```

- `cron` is a five-field cron expression in the workspace timezone, validated with
  the existing schedule code. `prompt` is 1 to 4,000 characters when enabled.
- The schedule service runs due agents at most once per minute. On startup it
  skips missed times (no catch-up runs) and saves the last fire time.
- A fire starts a turn with `prompt` as the user input in a new session with
  channel `schedule` and session key `schedule:{agent_id}:{timestamp_ms}`. The
  reply is stored for monitoring. Scheduled turns respect memory, knowledge,
  tools, guardrails, and budget, and never send to external channels.
- Changes to the schedule are picked up without a restart.

### Channels

`AgentChannel` is `{ "id": "uuid", "kind": string, "enabled": boolean, "config": object }`.
There is at most one channel of each kind per agent.

| `kind` | `config` | Notes |
| --- | --- | --- |
| `web` | `{ "title": "", "welcome_message": "", "access": "public" or "password", "password_credential": null or id, "allowed_origins": "" }` | Public chat page at `/agent/{slug}` and widget at `/agent/{slug}/widget.js`. Same access, origin, CSP, and rate-limit rules as the workflow chat trigger. Title defaults to the agent name. `password_credential` is a `bearer` credential. |
| `api` | `{}` | OpenAI-compatible routes under `/v1/{slug}`. |
| `whatsapp_cloud` | `{ "credential_id": "uuid" }` | `whatsapp_cloud` credential. Webhook `/agent-hook/{channel_id}`. |
| `instagram` | `{ "credential_id": "uuid" }` | `instagram` credential. Webhook `/agent-hook/{channel_id}`. |
| `whatsapp_web` | `{}` | QR pairing through `whatsapp-rust`. No credential. Persistent session under the data directory. |

Meta webhook routes for `whatsapp_cloud` and `instagram`:

- `GET /agent-hook/{channel_id}` verifies `hub.mode=subscribe` and
  `hub.verify_token` against the credential's verify token and returns
  `hub.challenge` as plain text; otherwise 403.
- `POST /agent-hook/{channel_id}` verifies `X-Hub-Signature-256` as HMAC-SHA256 of
  the raw body with the credential's `app_secret` (constant time). Invalid
  signatures get 403. Valid requests queue the message and return 200 quickly.
- Events are deduplicated by the provider message ID in `agent_channel_events`.
  Only text messages are handled; statuses, echoes, reactions, and media are
  ignored. Unknown or disabled channels get 404.
- Inbound text maps to session key `wa:{sender}` for WhatsApp Cloud and
  `ig:{sender}` for Instagram. One turn runs per message, sequentially per
  session. The assistant reply is split into at most 8 chunks at paragraph,
  sentence, or 1,000-character boundaries and sent through the Graph API:
  - WhatsApp Cloud: `POST {base}/{phone_number_id}/messages` with
    `{ "messaging_product": "whatsapp", "recipient_type": "individual", "to", "type": "text", "text": { "body" } }`.
  - Instagram: `POST {base}/{ig_user_id}/messages` with
    `{ "recipient": { "id": sender }, "message": { "text" } }`.
- The Graph API base defaults to `https://graph.facebook.com/v23.0`; tests set
  the `meta.api_base` setting or `IRONPIPE_META_API_BASE`. Public webhook body
  limit is 1 MiB. Rate limits and timeouts apply per existing public-route rules.
- Send failures are logged without tokens and stored on the assistant message's
  `error` field.

WhatsApp Web channel endpoints (authenticated):

- `POST /api/agents/{id}/channels/{channel_id}/pair` starts or refreshes pairing.
- `GET /api/agents/{id}/channels/{channel_id}/status` returns
  `{ "state": "disconnected" | "pairing" | "connected", "qr": string | null, "me": string | null, "error": string | null }`.
- `POST /api/agents/{id}/channels/{channel_id}/logout` unlinks and removes the
  stored session.
- Inbound direct-message text maps to session key `waweb:{chat_jid}`; replies are
  sent to the same chat. Ignore messages from self, groups, status broadcasts, and
  non-text messages. Split replies at 4,000 characters.

## Storage

Migration `crates/store/migrations/0003_agents.sql` adds:

| Table | Main columns |
| --- | --- |
| `agents` | id, name, slug unique, description, instructions, model text, memory text, web_search text, guardrails text, budget text, schedule text, revision, created_at, updated_at |
| `agent_channels` | id, agent_id, kind, enabled, config, created_at, updated_at; unique on agent_id and kind |
| `agent_tools` | id, agent_id, kind, name, description, workflow_id, trigger_node, parameters, enabled, created_at; unique on agent_id and upper(name) |
| `agent_knowledge_files` | id, agent_id, name, filename, format, content, size_bytes, created_at |
| `agent_knowledge_chunks` | id, agent_id, file_id, idx, text |
| `agent_knowledge_fts` | FTS5 virtual table: text, agent_id UNINDEXED, chunk_id UNINDEXED |
| `agent_sessions` | id, agent_id, channel, session_key, title, external_user, created_at, updated_at; unique on agent_id, channel, session_key |
| `agent_messages` | id, agent_id, session_id, role, content, tool_calls, tool_call_id, name, model, tokens_in, tokens_out, error, created_at |
| `agent_usage` | agent_id, day (YYYY-MM-DD UTC), tokens_in, tokens_out, requests; primary key agent_id and day |
| `agent_channel_events` | channel_id, external_id, created_at; primary key channel_id and external_id |
| `agent_schedule_state` | agent_id primary key, last_fired_at |

IDs are UUIDv7 text; times are UTC milliseconds; JSON columns are text. Deleting an
agent deletes all its rows in one transaction, including FTS entries.

Core adds `AgentStore`, `AgentKnowledgeStore`, `AgentSessionStore`, and
`AgentUsageStore` traits (all part of `Store`) with records, errors, and in-memory
fakes in the test kit, plus a conformance suite. Core also adds an
`AgentWorkflowRunner` trait with a method that runs a published workflow from a
trigger node with one input item and returns its final output items or a short
error, implemented by the server on top of the engine. The key store operations
are:

- Agent CRUD with revision check on update, slug uniqueness, and atomic delete.
- Channel, tool, knowledge file, and chunk CRUD; chunk search by agent and query
  returning the best chunks by rank (FTS5 `MATCH` with OR-ed sanitized tokens and
  `bm25`, limit).
- Session find-or-create by `(agent_id, channel, session_key)`, update on message,
  list with counts, read messages in order, delete a session.
- Append message, add usage for a UTC day, read day and month totals, record and
  check channel event dedupe, read and save schedule last fire time.

## Runtime

The runtime lives in `crates/ai/src/agent/**` (module `ironpipe_ai::agent`).
`crates/knowledge` converts knowledge files to Markdown and chunks them. The server
wires the runtime with a `Store`, `CredentialResolver`, HTTP client, and an
`AgentWorkflowRunner` implemented by the server on top of the engine.

A turn takes an agent, session key, channel, user text, optional explicit history
for the OpenAI-compatible endpoint, and a cancellation token. It reports streaming
events (`text` deltas, `tool_start`, `tool_end`, `done`, `error`) and returns the
final assistant text, model used, usage, and saved messages.

Order of a turn:

1. Check budget before any model call. A tripped budget returns the budget message.
2. Apply input guardrails, including `topical_alignment` through the model. A block
   returns the block message and stores both messages.
3. Build the system prompt from instructions plus retrieved knowledge chunks
   (top 4 by score for the user text, each under 1,200 characters, headed
   "Knowledge"). Add tool definitions for enabled workflow tools and `web_search`.
4. Build history from memory (last `limit` messages) or the explicit history.
5. Call the model with OpenAI-compatible tools. Try the primary, then each fallback
   in order when a call fails with a network error, timeout, HTTP 408/429/5xx, an
   invalid API key, or an empty response. Do not fall back on other 4xx validation
   errors. Stream text deltas to the caller. If the primary fails before any text
   was sent, try the next choice; after partial text, fail the turn.
6. If the response has tool calls, run each tool (max 8 model rounds per turn),
   append assistant tool-call messages and tool-result messages, add usage, check
   the budget again, and call the model again. Rounding stops with a clear error
   after 8 rounds. Tool errors are sent to the model as tool results.
7. Apply output guardrails to the final text. Store messages and usage. Return.

Tool-call support is added to the existing OpenAI-compatible client: requests send
`tools` and `tool_choice: "auto"` when tools exist; messages accept `tool` role
with `tool_call_id` and assistant messages with `tool_calls`; streaming accumulates
streamed tool-call argument deltas; non-streaming and streaming both return
`tool_calls`. Models or providers that answer with plain text still work.

No secret ever appears in errors, logs, messages, or session records. The runtime
maps provider errors to short user-safe text and keeps details out of stored
messages. Tests use local mock HTTP servers; no real provider is needed.

## HTTP API

All `/api/agents` routes need a session cookie or API token, and cookie writes need
a matching `Origin`, like other `/api` routes.

| Method and path | Purpose |
| --- | --- |
| `GET, POST /api/agents` | List details; create an agent with defaults (`name`, optional `description`, `instructions`) |
| `GET, PUT, DELETE /api/agents/{id}` | Read detail; replace the aggregate with revision check; delete |
| `POST /api/agents/{id}/chat` | Test chat. JSON `{ "session": null or string, "message": string }`; returns `text/event-stream` (see events below) |
| `GET /api/agents/{id}/sessions` | List sessions; optional `channel`, `limit`, `offset` query |
| `GET, DELETE /api/agents/{id}/sessions/{session_id}` | Read messages; delete session |
| `GET /api/agents/{id}/knowledge` | List knowledge file metadata |
| `POST /api/agents/{id}/knowledge` | Upload JSON `{ "filename": string, "content_base64": string }`; returns metadata |
| `GET, DELETE /api/agents/{id}/knowledge/{file_id}` | Read the Markdown content; delete file and chunks |
| `GET /api/agents/{id}/channels/{channel_id}/status` | WhatsApp Web status |
| `POST /api/agents/{id}/channels/{channel_id}/pair` | Start WhatsApp Web pairing |
| `POST /api/agents/{id}/channels/{channel_id}/logout` | Unlink WhatsApp Web |

`PUT /api/agents/{id}` accepts `{ "revision": u64, "name", "slug", "description",
"instructions", "model", "memory", "web_search", "guardrails", "budget",
"schedule", "channels", "tools" }`. New channels and tools without an `id` get
one; removed ones are deleted. It validates every referenced credential, workflow,
trigger node, slug, tool name, guardrail field, budget field, and schedule cron,
returning 422 with issues path `channels[0].config.credential_id` and similar.
A stale revision returns 409 `revision_conflict` with the current revision, like
workflows. Test chat uses session `session` when given (prefixed `test:` when
missing) under channel `test`.

Streaming chat events (test chat and the public web chat) are `text/event-stream`
with one JSON object per `data:` line:

| Event | Shape |
| --- | --- |
| Text delta | `{ "type": "text", "text": string }` |
| Tool started | `{ "type": "tool_start", "name": string }` |
| Tool finished | `{ "type": "tool_end", "name": string, "ok": boolean }` |
| Turn finished | `{ "type": "done", "message": MessageView, "model": string or null, "usage": { "tokens_in", "tokens_out" } }` |
| Turn failed | `{ "type": "error", "message": string }` |

The stream ends after `done` or `error`. The user's message and the assistant's
final message are saved before `done`.

Knowledge uploads:

- Accepted extensions: `.md`, `.markdown`, `.txt`, `.csv`, `.docx`, `.xlsx`.
- Limits: 2 MiB per file, 20 files and 20 MiB per agent. Unknown extensions or
  invalid files return 422 with a clear message.
- `.txt` and `.md` are kept as UTF-8. `.csv` becomes a Markdown table. `.docx`
  becomes paragraphs (headings for `Heading` styles, lists as `-`, tables as
  Markdown tables). `.xlsx` converts each sheet to a heading and a Markdown table.
- Chunks are 1,000 characters with 100 characters of overlap, split at paragraph,
  then sentence, then word boundaries when possible.
- A file's stored `content` is the converted Markdown. Chunks live in the chunk
  table and FTS index. Re-uploading a file name is allowed and adds another file.

## Public routes

| Route | Purpose |
| --- | --- |
| `GET /agent/{slug}`, `POST /agent/{slug}/message` | Agent web chat page and streaming message endpoint (when the web channel is enabled) |
| `GET /agent/{slug}/widget.js` | Embeddable widget script, like `/chat/{path}/chat.js` |
| `POST /agent/{slug}/unlock` | Shared-password unlock for a password web channel |
| `GET /v1/{slug}/models` | OpenAI-compatible model list |
| `POST /v1/{slug}/chat/completions` | OpenAI-compatible chat completions, streaming or not |
| `GET, POST /agent-hook/{channel_id}` | Meta webhooks for WhatsApp Cloud and Instagram |

The public web chat reuses the workflow chat protections: same-origin writes,
visitor cookie for a stable `web:{visitor}` session, 16 KiB body limit, 4,000
character messages, shared-password unlock with rate limiting, and 20 messages
per minute per visitor. Widget embedding follows `allowed_origins` and CSP
`frame-ancestors`. Page and widget markup escape all user and model text.

The OpenAI-compatible routes require `Authorization: Bearer <API token>` with an
existing ironpipe API token. Requests with a wrong or missing token get 401.
`POST /v1/{slug}/chat/completions` accepts
`{ "model": optional string, "messages": [{ "role": "system"|"user"|"assistant", "content": string }], "stream": optional bool, "user": optional string }`.
The last user message is the input; earlier user and assistant messages are the
history for this call (when memory is enabled and the request has only that one
user message, stored session memory is used). System messages are appended to the
agent instructions as "Additional instructions from the API client". The session
key is `api:{user}` when `user` is non-empty, else `api:default`. Responses match
the OpenAI shape: `{ "id": "chatcmpl-…", "object": "chat.completion", "created":
unix seconds, "model": "<model used>", "choices": [{ "index": 0, "message": { "role": "assistant", "content": "…" }, "finish_reason": "stop" }], "usage": { "prompt_tokens", "completion_tokens", "total_tokens" } }`.
Streaming sends `data: {"id","object":"chat.completion.chunk","created","model","choices":[{"index":0,"delta":{"content":"…"},"finish_reason":null}]}\n\n` chunks, a final chunk with `finish_reason: "stop"` and optional usage, then
`data: [DONE]\n\n`. Errors use `{ "error": { "message", "type", "code" } }` with
status 400, 401, 404, 409, 422, or 429. `/v1/{slug}/models` returns one model
entry `{ "id": "agent-{slug}", "object": "model", "created": unix seconds, "owned_by": "ironpipe" }`.

## Setup profile

The owner record gains `full_name` and `email`. `POST /api/setup` requires both in
addition to password and timezone; `GET /api/me` returns them; `PUT /api/me`
updates them (both validated). Existing databases migrate with empty strings, and
the setup page asks for full name, email, password, confirm password, and timezone.
A full name is 1 to 120 characters; an email is 3 to 254 characters and contains a
local part, `@`, and a domain with a dot. The sign-in form stays password only.

## Security

- Public agent pages, widget, message endpoints, webhooks, and OpenAI-compatible
  routes escape output, validate origins, limit body sizes, timeouts, and rate
  limits like existing public routes.
- Meta webhook signatures are always verified; missing app secrets or verify
  tokens are validation errors when saving a channel.
- API tokens and credentials never appear in agent JSON, logs, sessions, or errors.
- Rate limits: OpenAI-compatible routes 60 requests per minute per token; web chat
  messages 20 per minute per visitor; Meta webhooks 120 per minute per channel
  after signature verification.
- Tool arguments come from the model and are untrusted: they are passed as normal
  workflow input, never interpolated into code, and tool names map only to the
  configured workflow ID.
