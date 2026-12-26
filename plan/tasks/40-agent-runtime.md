# Task 40: Agent runtime

Run agent turns with model fallbacks, tools, memory, guardrails, budgets, and web search.

| Field | Value |
| --- | --- |
| Branch | `feat/40-agent-runtime` |
| Wave | 13 |
| Depends on | 39 |
| Unblocks | 42 |

Read `plan/README.md`, `plan/AGENTS.md` (especially "Agent shapes", "Runtime",
"Tools", "Guardrails", "Budget", and "Web search"), and the existing
`crates/ai/src/client.rs` and tests before starting.

## Owned files

`crates/ai/**`, `Cargo.toml` and `Cargo.lock` (only to add a workspace dependency for
regex, if needed; report it)

Do not edit core, store, server, web, or other plan files. If a core trait is
missing or wrong, report the exact change instead of editing `crates/core`.

## Build

- **Client tool calling:** Extend the OpenAI-compatible client so requests accept
  `tools` and `tool_choice`, messages accept the `tool` role with `tool_call_id`,
  and assistant messages can carry `tool_calls`. Parse non-streaming and streamed
  tool calls (including fragmented argument deltas), usage, and finish reasons.
  Keep existing chat, structured output, memory, and streaming behavior and their
  tests unchanged.
- **Agent runtime module:** Add `crates/ai/src/agent/**` and export it. Provide an
  `AgentRuntime` that runs one turn from an `Agent`, a session key and channel, the
  user input, optional explicit history, a streaming sink, and a cancellation
  token. It uses core store traits, `CredentialResolver`, an HTTP client,
  `AgentWorkflowRunner`, and the clock. Return the final assistant text, model
  used, and usage; never return or log credential values.
- **Turn order:** Implement the order in `plan/AGENTS.md`: budget check, input
  guardrails, prompt with retrieved knowledge and enabled tools, history from
  memory or explicit history, model calls with primary then ordered fallbacks,
  tool execution loop (maximum 8 model rounds), output guardrails, message and
  usage storage. Persist the user message before the model call and the final
  assistant message (or error message) after; store tool messages with their
  `tool_calls` and `tool_call_id` where the contract requires them. A blocked,
  budget-stopped, or failed turn still records both user and assistant text so the
  monitor sees it.
- **Fallbacks:** Try the primary, then each fallback in order on transport errors,
  timeouts, HTTP 408/429/5xx, invalid API keys, or empty responses. Do not fall
  back on other 4xx validation errors. Stream text to the sink immediately. If a
  choice fails before any text was sent, continue to the next choice; after partial
  text, fail the turn with a clear error.
- **Memory:** When memory is enabled load the last `limit` messages of the session
  from the store; when disabled use only the current input. Always store messages.
- **Tools:** Build OpenAI tool definitions from enabled workflow tools and
  `web_search`. Validate arguments as JSON; workflow tools run through
  `AgentWorkflowRunner` with the chosen trigger node and one input item, with a 120
  second timeout and 32 KiB result truncation. Tool failures become tool-result
  text for the model, not a failed turn. Tool `web_search` calls Exa at
  `{base}/search` with the `exa` credential (`x-api-key`), respecting
  `max_results`, truncating text to 4,000 characters per result, and reading the
  base from `exa.api_base` with the `IRONPIPE_EXA_API_BASE` environment override.
  Never retry Exa more than once.
- **Guardrails:** Implement every rule in `plan/AGENTS.md` for input and output,
  with actions, block messages, safe escaping, PII Luhn validation, secret-key
  patterns, URL host matching including subdomains, jailbreak and NSFW heuristics,
  `max_chars`, and topical alignment through the model (explicit `no` blocks;
  provider failure or an unexpected reply does not). Blocked input or output
  returns the block message without running tools.
- **Budget:** Check the enabled daily and monthly limits before each model call and
  before guardrail classifier calls; record tokens from provider usage or the
  documented character estimate into `agent_usage` after every model response and
  count classification calls too. Stop with the configured or default budget
  message once a limit is reached. Concurrent turns share the store totals.
- **Streaming events:** Expose an event enum with text deltas, tool start/end, and
  errors so the server can encode the SSE format in `plan/AGENTS.md`.
- **Tests:** Use the core fakes and local mock HTTP servers. Cover:
  - Non-streaming and streaming replies, fragmented tool-call deltas, and usage.
  - Primary success, each fallback trigger, no fallback on 400, and partial-text
    failure.
  - Memory on/off, limits, session isolation, and explicit history.
  - Workflow tools: success, failure, timeout, missing published workflow, result
    truncation, trigger-node choice, max rounds, tool argument errors.
  - Exa search success, HTTP error, truncation, and credential not leaking.
  - Every guardrail rule in block and redact modes, both directions, block
    messages, and a blocked turn making no extra model call except topical
    classification.
  - Budget checks before calls, usage across days and months, estimates when
    usage is absent, and the block message.
  - Cancellation and no secret values in errors or stored messages.

## Acceptance

- All behaviors and order rules in `plan/AGENTS.md` are implemented with tests;
  existing AI step tests still pass.
- No test uses the internet or a real model; mock servers cover every provider
  exchange.
- No credential, API key, or secret appears in messages, storage, or errors.
- `cargo test` for the ai crate, Clippy with warnings as errors, and `just check`
  pass. Everything in the definition of done in `plan/README.md` is met.
