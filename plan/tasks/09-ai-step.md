# Task 09: AI client and AI step

Provide one AI step that works with any OpenAI-compatible API, including Ollama.

| Field | Value |
| --- | --- |
| Branch | `feat/09-ai-step` |
| Wave | 3 |
| Depends on | [02](02-core-contracts.md) |
| Unblocks | [16](16-config-api.md), [22](22-forms-chat.md) |

Read `plan/README.md` and `plan/ARCHITECTURE.md` before starting.

## Owned files

`crates/ai/**`

## Build

- Build a chat completions client with streaming, cancellation, timeouts, and typed errors.
- The credential holds a base URL and an optional key.
- Parameters: model, system prompt, message, temperature, maximum output, memory, and output format.
- Memory uses `ChatStore` with a session expression and a message limit. Save both messages only after success.
- Structured output takes a JSON Schema, validates the reply, and tries one repair before failing.
- If a provider lacks native structured output, fall back to instructions plus validation.
- Output text or parsed data, model, finish reason, and token usage when available.
- Provide a function that lists available models.
- Send streamed text through `stream_text`, so the chat page can show it live.

## Acceptance

- A mock server covers success, streaming, malformed chunks, rate limits, cancellation, and wrong keys.
- Sessions and workflows never see each other's memory.
- Failed structured output shows the validation problem.
- No test needs a real model. An optional manual test for Ollama is documented.
- Everything in the definition of done in `plan/README.md` is met.
