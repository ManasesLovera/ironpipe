# Chat trigger

Starts a workflow when a visitor sends a message in the public chat page.
Settings: [Chat trigger reference](../../reference/steps/trigger-chat.md).

Published workflows show the chat at `/chat/{path}`. The page can be
embedded with `/chat/{path}/chat.js` when allowed origins are set.

## Input

Each message becomes one item:

```json
{ "message": "Where is my order?", "session": "aB3..." }
```

`session` identifies the visitor's conversation. Pass it to the AI step's
`memory_session` setting to keep memory per conversation.

## Reply

The chat shows the text of the run's last output item when it has a
`text` field. The AI step produces `text`, so a workflow that ends in an
AI step replies with the model's answer. Streamed model text appears as
it arrives. If the run waits, fails, or has no `text` output, the chat
shows an error instead of a reply.

Chat workflows cannot pause and continue with a reply later. Use the
Telegram step or a webhook for long-running conversations.

## Settings

- **Path**: URL segment for `/chat/{path}`.
- **Welcome message**: first message shown when the page opens.
- **Access**: `public` or `password`. Shared password mode uses the
  token of a `bearer` credential as the password.
- **Allowed origins**: comma-separated origins for embedding the chat
  widget. Leave empty to allow same-origin use only.

Messages are limited to 4000 characters and 20 per minute per visitor.
Messages and replies are saved in conversation history.

## Example

[support-chatbot.json](../../../examples/support-chatbot.json) replies with
an AI model that remembers the conversation:

```json
{
  "id": "chat",
  "type": "trigger.chat",
  "type_version": 1,
  "name": "Support chat",
  "params": {
    "path": "support",
    "welcome_message": "Hi! Ask me anything about your order.",
    "access": "public",
    "allowed_origins": ""
  }
}
```
