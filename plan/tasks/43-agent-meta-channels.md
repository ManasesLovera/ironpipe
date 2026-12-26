# Task 43: Agent channels for WhatsApp Cloud and Instagram

Connect agents to WhatsApp and Instagram through Meta's official APIs.

| Field | Value |
| --- | --- |
| Branch | `feat/43-agent-meta-channels` |
| Wave | 15 |
| Depends on | 42 |
| Unblocks | 44, 47 |

Read `plan/README.md`, `plan/AGENTS.md` ("Channels", "Agent shapes", "HTTP API",
"Security"), and the existing public webhook, Telegram, and chat routes for patterns.

## Owned files

`crates/server/src/agents/meta.rs`, `crates/server/src/agents/mod.rs` (module and
wiring only), `crates/server/src/routes/agent_hooks.rs`,
`crates/server/src/routes/mod.rs` (router merge only), `crates/server/src/state.rs`
(only if a service handle is needed), `crates/server/tests/agents_meta/**`

Do not edit web, core, store, ai, or other plan files.

## Build

- **Webhook route:** Add `GET` and `POST /agent-hook/{channel_id}` merged outside the
  authenticated API group. Look up the channel; a missing, disabled, or wrong-kind
  channel returns 404. Only `whatsapp_cloud` and `instagram` channels use this route.
- **Verification:** On `GET`, require `hub.mode=subscribe`, compare
  `hub.verify_token` in constant time with the credential's `verify_token` (trimmed
  form-encoded query), return `hub.challenge` as plain text with 200, and otherwise
  403. On `POST`, read the raw body with a 1 MiB limit, require
  `X-Hub-Signature-256: sha256=<hex>` matching HMAC-SHA256 with the credential's
  `app_secret` in constant time, return 403 on a bad or missing signature, and 200
  after queuing work. Decrypt the credential through the server secret service and
  never log it.
- **Payload handling:** Parse WhatsApp Cloud `entry[].changes[].value.messages[]`
  and Instagram `entry[].messaging[]` payloads. Handle only inbound text messages
  from other users; ignore statuses, receipts, echoes, reactions, media, and
  unknown objects. Deduplicate with `agent_channel_events` by provider message ID
  before scheduling a turn; duplicates get 200 and no turn.
- **Turn execution:** Use the agent runtime with channel kind `whatsapp_cloud` or
  `instagram`, session key `wa:{sender}` or `ig:{sender}`, and the text as input.
  Serialize turns per session with an in-memory per-session lock so replies keep
  order; allow other sessions in parallel. Store messages before sending.
- **Reply sending:** Split replies into at most 8 chunks at paragraph, sentence, or
  1,000-character boundaries, and send each through the Graph API using the
  credential's `access_token` as a bearer header. Use the base URL from the
  `meta.api_base` setting, else `IRONPIPE_META_API_BASE`, else
  `https://graph.facebook.com/v23.0`. The WhatsApp endpoint is
  `POST {base}/{phone_number_id}/messages` and the Instagram endpoint is
  `POST {base}/{ig_user_id}/messages` with the bodies from `plan/AGENTS.md`. Send
  chunks in order; on failure log without secrets and store a short error on the
  assistant message's `error` field. Ignore empty replies.
- **Rate limits:** Apply the existing limiter at 120 requests per minute per
  channel after signature verification; return 429 with `Retry-After` when limited.
  Do not let background turn failures fail the webhook response.
- **Tests:** Use the real store and agent runtime with a local mock AI server and a
  local mock Graph API via the setting; encrypt test credentials through the test
  helpers. Cover verification success and failure, signature success, tampering,
  missing header, payload parsing for both platforms, ignored event kinds, duplicate
  delivery, session mapping and ordering, reply splitting and order, send failure
  storage, missing/disabled channels, rate limiting, and credentials never appearing
  in logs or errors.

## Acceptance

- Both Meta channels verify webhooks, validate signatures, deduplicate, run agent
  turns, and send chunked replies via the documented endpoints.
- Channel tests cover every listed case and pass without network access.
- No secret is written to logs, stored error text, or responses; existing webhook
  behavior is unchanged.
- `cargo test` for the server crate, Clippy with warnings as errors, and `just check`
  pass. Everything in the definition of done in `plan/README.md` is met.
