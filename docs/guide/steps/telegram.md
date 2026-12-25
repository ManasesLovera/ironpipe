# Telegram

Sends a Telegram message. Settings:
[Telegram reference](../../reference/steps/action-telegram.md). Input
`main`, output `main`.

Add a **Telegram bot** credential with the token from BotFather.

## Settings

- **Bot credential**: a `telegram` credential.
- **Chat ID**: numeric chat ID or `@channelusername`. This setting
  allows expressions, such as `{{ $steps.chat.chat_id }}`.
- **Message**: the text to send. Long text is split at word boundaries
  into messages of at most 4096 UTF-16 code units.
- **Formatting**: plain text, HTML, Markdown, or MarkdownV2.
- **Reply to message ID**: optional message ID to reply to.
- **Buttons**: link buttons with `text` and `url`. URLs must start with
  `http://` or `https://`. Up to 100 buttons, one per row.

Telegram rate limits are retried when Telegram asks to wait, up to 5
times per chunk. Bot tokens never appear in errors or logs.

The step does not keep input fields; so after an AI step, read the chat
ID from the trigger with `$steps.<trigger-id>.chat_id`.

## Example

[telegram-bot.json](../../../examples/telegram-bot.json) answers a message
with AI and sends the reply:

```json
{
  "id": "send",
  "type": "action.telegram",
  "type_version": 1,
  "name": "Send reply",
  "params": {
    "credential": "YOUR-TELEGRAM-CREDENTIAL-ID",
    "chat_id": "{{ $steps.chat.chat_id }}",
    "text": "{{ $json.text }}",
    "reply_to_message_id": "{{ $steps.chat.message_id }}"
  }
}
```
