# Task 44: WhatsApp Web channel with QR pairing

Connect agents to WhatsApp Web with a Baileys-style Rust library and QR pairing.

| Field | Value |
| --- | --- |
| Branch | `feat/44-agent-whatsapp-web` |
| Wave | 16 |
| Depends on | 43 |
| Unblocks | 47 |

Read `plan/README.md`, `plan/AGENTS.md` ("Channels", "WhatsApp Web channel
endpoints", "Security"), and the server service and state wiring before starting.

## Owned files

`crates/server/src/agents/whatsapp_web.rs`, `crates/server/src/agents/mod.rs` (module
and wiring only), `crates/server/src/routes/agent_whatsapp_web.rs`,
`crates/server/src/routes/mod.rs` (router merge only), `crates/server/src/routes/agents.rs`
(sync calls after agent changes only), `crates/server/src/state.rs` (service handle
only), `crates/server/src/services/mod.rs` and `crates/server/src/lib.rs` (startup
wiring only), `Cargo.toml`, `Cargo.lock`, `crates/server/Cargo.toml`,
`crates/server/tests/agents_whatsapp_web/**`

Do not edit web, core, store, ai, or other plan files.

## Build

- **Dependency research and adapter:** Evaluate `whatsapp-rust` 0.9 (a Rust WhatsApp
  Web client) and add it to the workspace. It must not create a second native
  SQLite link conflict with `sqlx`; if its default SQLite backend conflicts, choose
  features or a storage implementation that avoids the conflict, or use another
  maintained Rust WhatsApp Web crate with a compatible license. Report the crate,
  version, features, and license in the summary. Keep the library behind a small
  `WhatsAppWebTransport` trait so all service logic can be tested with a fake and
  so a future swap stays local.
- **Service:** Add a `WhatsAppWebService` kept in `AppState`. On startup, start one
  task per enabled `whatsapp_web` channel. Subscribe to the agent change
  broadcast (or sync after agent create, update, and delete via
  `routes/agents.rs`) so enabling, disabling, editing, or deleting an agent starts,
  stops, or restarts its bots. Store per-channel session data under
  `{data_dir}/agents/whatsapp-web/` with directory mode `0700` and file mode `0600`;
  deleting the channel or agent removes the files after stopping the task.
- **Pairing and status:** Implement the three endpoints in `plan/AGENTS.md`
  (`pair`, `status`, `logout`), authenticated like other `/api` routes. `pair`
  starts or refreshes pairing when the channel is disabled? Return 409 if disabled
  or not `whatsapp_web`. Status returns `{ state, qr, me, error }` where `qr` is
  the current pairing string while `state` is `pairing`, cleared when connected or
  stopped, and `error` is a short user-safe message. Never expose library errors
  containing credentials. `logout` disconnects, deletes the stored session, and
  resets state to `disconnected`.
- **Inbound and replies:** Forward inbound text from other users to the agent
  runtime under channel `whatsapp_web` with session key `waweb:{chat_jid}`. Ignore
  messages from self, group chats, status broadcasts, newsletters, and non-text
  content. Serialize turns per session. Split replies at 4,000 characters with the
  same boundary rules as Meta channels and send them to the same chat; log send
  failures without secret data and store a short error on the assistant message's
  `error` field.
- **Robustness:** Reconnect with increasing delays after disconnects, survive
  malformed events, stop every task on server shutdown, and log connection state
  changes at info level without message contents or credentials.
- **Tests:** Implement the fake transport and test: startup sync, pair flow through
  `pairing`, QR rotation, `connected`, `disconnected`, logout and file cleanup,
  agent update enabling/disabling, delete cleanup, inbound filtering, session keys,
  per-session ordering, long reply splitting, send failures stored on the message,
  reconnect backoff with paused time, and no state or file leaks. Exercise the
  real adapter's event-to-text conversion with unit tests if it exposes that seam;
  never open a real WhatsApp connection in tests.

## Acceptance

- A workspace build includes the WhatsApp Web dependency with no duplicate native
  library errors, and the crate and features are documented in the summary.
- The three endpoints and the service follow every rule in `plan/AGENTS.md` and all
  tests pass without network access or real pairing.
- Session files use the documented permissions and are removed on logout and delete.
- `cargo test` for the server crate, Clippy with warnings as errors, and `just check`
  pass. Everything in the definition of done in `plan/README.md` is met.
