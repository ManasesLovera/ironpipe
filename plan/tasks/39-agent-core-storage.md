# Task 39: Agent core types and storage

Define the agent domain types and persist every agent record in SQLite.

| Field | Value |
| --- | --- |
| Branch | `feat/39-agent-core-storage` |
| Wave | 12 |
| Depends on | None |
| Unblocks | 40, 41 |

Read `plan/README.md`, `plan/ARCHITECTURE.md`, `plan/AGENTS.md` (all of it, especially
"Agent shapes" and "Storage"), and the existing `crates/core` and `crates/store` tests
and fakes before starting.

## Owned files

`crates/core/src/agent.rs`, `crates/core/src/store/agent.rs`,
`crates/core/src/store/mod.rs`, `crates/core/src/lib.rs`, `crates/core/src/testkit/**`,
`crates/core/tests/**`, `crates/store/migrations/0003_agents.sql`,
`crates/store/src/agent.rs`, `crates/store/src/lib.rs`, `crates/store/tests/**`
(and `crates/store/Cargo.toml` only if a dependency is truly required; report it).

Do not edit server, web, or other plan files.

## Build

- **Types:** Implement every shape in `plan/AGENTS.md`: `Agent`, `AgentModel`,
  `ModelChoice`, `AgentMemory`, `AgentWebSearch`, `AgentGuardrails` and each rule
  object, `AgentBudget`, `AgentSchedule`, `AgentChannel`, `AgentTool`,
  `AgentKnowledgeFile`, `AgentChunk`, `AgentSession`, `AgentMessage`, `AgentUsage`,
  and the view summaries where they belong in core. Use `serde` with
  `deny_unknown_fields` where the contract rejects unknown fields, lowercase
  snake_case JSON names, defaults exactly as documented, and UUIDv7 text IDs.
- **Validation:** Add functions that validate every agent-shape field in
  `plan/AGENTS.md` and return `Vec<Issue>` with JSON paths such as `name`,
  `model.primary.credential_id`, `guardrails.input.pii.action`,
  `budget.daily_tokens`, `channels[0].config.allowed_origins`. Reject unknown rule
  names, wrong action values, duplicate channel kinds, duplicate tool names
  (case-insensitive), bad slugs, bad tool names, and out-of-range numbers. Cron
  syntax is checked by the server because `core` cannot depend on `triggers`.
- **Runner trait:** Add the `AgentWorkflowRunner` async trait in core as described in
  `plan/AGENTS.md`, with its request/result or error types. It reports final output
  items or a short error string and never owns secrets.
- **Store traits:** Add `AgentStore`, `AgentKnowledgeStore`, `AgentSessionStore`, and
  `AgentUsageStore` and include them in the `Store` supertrait. Cover:
  - Agent create, read, list, update with revision check (`RevisionConflict` with the
    current revision), slug uniqueness, and delete cascade.
  - Channel, tool, and knowledge-file CRUD; knowledge file delete removes chunks
    and FTS entries; chunk insert and search by agent and query.
  - Session find-or-create by `(agent_id, channel, session_key)`, list ordered by
    `updated_at` descending with message count and token sums, read ordered by
    `created_at` then insertion order, delete, message append, and setting a
    stored message's `error` text by ID.
  - Usage add for a UTC day and read day/month totals.
  - Channel event dedupe with insert returning whether it was new, plus prune.
  - Agent schedule last-fire read and save.
  - Every list and update operation is atomic and deterministic.
- **SQLite migration:** Add `0003_agents.sql` with all tables and the FTS5 virtual
  table from `plan/AGENTS.md`, foreign keys and cascades, unique constraints, and
  indexes needed for session listing. Enable FTS5 support through the bundled SQLite.
- **SQLite implementation:** Implement every trait in `crates/store`. Search
  sanitizes the query into alphanumeric tokens joined with `OR`; an empty token list
  returns no chunks. Use FTS5 `MATCH` with `bm25` ranking and return chunk text and
  file metadata ordered by rank then chunk order. Deleting an agent or a knowledge
  file removes FTS rows in the same transaction.
- **Fakes and conformance:** Add in-memory fakes for all four traits in the test
  kit and extend the conformance suite so both SQLite and the fakes pass identical
  tests: revision conflicts, unique slug, cascade delete, chunk search ranking,
  dedupe, usage addition and month sums across month boundaries, session upsert
  ordering, and timestamps supplied by callers.
- **Docs:** Public Rust items have doc comments. No `unwrap` or `expect` outside
  tests, no `unsafe`, no placeholder code.

## Acceptance

- Every shape in `plan/AGENTS.md` round-trips through JSON; unknown fields are
  rejected where specified.
- Validation tests cover each rule and each issue path.
- `AgentStore`, knowledge, session, and usage conformance tests pass against both
  the in-memory fakes and SQLite; FTS5 search works on an in-memory and file
  database.
- A fresh database migrates from `0001_initial.sql` through the new migrations, and
  deleting an agent leaves no rows in any agent table.
- `cargo test` for the core and store crates, Clippy with warnings as errors, and
  `just check` pass. Everything in the definition of done in `plan/README.md` is met.
