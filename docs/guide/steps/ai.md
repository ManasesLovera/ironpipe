# AI

Generates text or structured JSON with an AI model. Settings:
[AI reference](../../reference/steps/ai-generate.md). Input `main`,
output `main`.

The step calls any OpenAI-compatible chat completions API. Add an **AI
provider** credential with its base URL and optional API key. For a
local Ollama server, use `http://localhost:11434/v1` and leave the API
key empty. The credential's connection test lists models from the
provider.

## Settings

- **Credential**: an `ai` credential.
- **Model**: model name, such as `gpt-4o-mini` or `llama3.2`.
- **System prompt**: optional instructions for the model.
- **Message**: the user message for each item. Use
  `{{ $json.message }}` to pass input data.
- **Temperature**: higher values give more varied replies (default 0.7).
- **Maximum output**: optional token limit.
- **Use memory**: remembers earlier messages per workflow and session
  key. **Session key** (required with memory) selects the conversation,
  for example `{{ $json.session }}`. **Message limit** is how many
  earlier messages to include (default 20).
- **Output format**: `text` or `json_schema`. With `json_schema`, give a
  JSON Schema in **Output schema** and the parsed value appears in
  `data`.

## Output

Each input item produces one output item:

```json
{
  "text": "The answer text",
  "data": { "sentiment": "positive" },
  "model": "gpt-4o-mini",
  "finish_reason": "stop",
  "usage": { "prompt_tokens": 12, "completion_tokens": 8 }
}
```

`data` is present only for a JSON schema reply. `usage` is present when
the provider reports token counts. The step does not keep the input
fields; read earlier items with `$steps.<id>` when you need them.

Replies are streamed to live listeners, such as the chat page.

## Example

[support-chatbot.json](../../../examples/support-chatbot.json) and
[telegram-bot.json](../../../examples/telegram-bot.json) both use memory:

```json
{
  "id": "reply",
  "type": "ai.generate",
  "type_version": 1,
  "name": "Write reply",
  "params": {
    "credential": "YOUR-AI-CREDENTIAL-ID",
    "model": "gpt-4o-mini",
    "system_prompt": "You are a concise support assistant.",
    "message": "{{ $json.message }}",
    "memory": true,
    "memory_session": "{{ $json.session }}",
    "memory_limit": 20
  }
}
```
