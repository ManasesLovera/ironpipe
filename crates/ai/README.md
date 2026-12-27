# ironpipe-ai

LLM client, the `ai.generate` step, and the agent runtime for ironpipe.

The client speaks the OpenAI chat completions protocol, so it works with OpenAI, Ollama,
and other compatible providers. The step plugs it into workflows with conversation memory
and structured output.

## Client

`AiClient` holds the base URL, an optional API key, the HTTP client, a timeout, and a
cancellation token. `AiClient::from_credential` reads the `ai` credential type, whose
fields are `base_url` and an optional `api_key`. The server and steps pass their existing
`reqwest::Client`, so network rules from `NodeContext::http()` apply.

- `chat` sends a non-streaming request.
- `chat_stream` streams text deltas to a callback.
- `list_models` and the free function `list_models` read `GET {base_url}/models`.
- `generate` adds streaming, schema validation, and one repair attempt.
- Network, timeout, cancellation, protocol, provider, and structured-output failures are
  typed in `AiError` and convert to `NodeError` with stable codes.

The default timeout is 120 seconds for a whole request, including reading a stream. Use
`with_timeout` and `with_cancel` to adjust it.

Provider error text is trimmed to 500 characters, and the API key is replaced with
`[redacted]` wherever it appears. Request headers are never included in error messages.

## Agent runtime

`agent::AgentRuntime` runs one turn of an agent in the order of `plan/AGENTS.md`: budget,
guardrails, knowledge and history, model calls with fallbacks, the tool loop, and storage.
The caller receives `TurnEvent`s while it runs and a `TurnOutcome` or `TurnError` at the end.

- Cancel a turn with `TurnRequest::cancel`; dropping the future leaves the reply unstored.
- When an output guardrail is on, the reply is sent in one piece after it is checked.
- `AgentWorkflowRunner` implementations can use `agent::select_trigger`.

## Step output

Each input item produces one output item with these fields:

| Field | Present | Meaning |
| --- | --- | --- |
| `text` | Always | The reply text. For structured output this is the raw JSON text. |
| `data` | Structured output only | The parsed JSON value. |
| `model` | Always | The answering model name. |
| `finish_reason` | Always | The provider's stop reason, or `null`. |
| `usage` | When reported | `prompt_tokens`, `completion_tokens`, and `total_tokens` when sent. |

When memory is enabled, `memory_session` is resolved as an expression and the last
`memory_limit` messages are loaded from `ChatStore` per workflow and session. The user and
assistant messages are appended only after the call succeeds, including after a
successful repair. Failures and cancellation save nothing.

## Structured output

`output_format: json_schema` takes `output_schema` and validates the reply with
`jsonschema`. Schemas must be self-contained: the dependency is built without network or
file resolvers, so remote `$ref` references fail instead of being fetched.

The step first asks for native structured output. If the provider rejects
`response_format` as unsupported, it retries with schema instructions in the system prompt
and local validation. After a reply fails validation, the step sends one repair request
with the validation problems and validates the result once more. If it still fails, the
step returns `ai_invalid_output` with the problems in the message and details.

## Tests

All tests run offline against local mock servers, including streaming responses split at
arbitrary byte boundaries and cancelled connections. Run them with:

```bash
cargo test -p ironpipe-ai --all-features
```

## Manual check with Ollama

No test needs a real model. To try a local Ollama installation:

```bash
ollama pull llama3.2
cargo run -p ironpipe-ai --example ollama -- http://localhost:11434/v1 llama3.2 "Say hello."
```

The example lists the models, then streams one reply to standard output. Ollama does not
need an API key; pass the base URL with `/v1` as shown.
