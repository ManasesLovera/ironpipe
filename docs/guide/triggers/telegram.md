# Telegram trigger

Starts a workflow when a Telegram bot receives a message. Settings:
[Telegram trigger reference](../../reference/steps/trigger-telegram.md).

Create a bot with BotFather, then add its token as a **Telegram bot**
credential. Published workflows start a long poller for each bot
credential they use. Publishing or unpublishing updates the pollers
without a restart.

## Input

Each message becomes one item with these fields:

- `update_id`, `message_id`, `date`
- `chat_id`, `chat_type`, `chat_title`
- `user_id`, `username`, `first_name`, `last_name`
- `text`, `caption`
- `is_command`, `command`, `command_args`
- `session` (the stable value `telegram:<chat_id>` for AI memory)
- `message` (the raw Telegram message object)

`command` is the command name without the slash or `@bot` suffix.
`command_args` is the text after it.

## Settings

- **Bot credential**: a `telegram` credential with the bot token.
- **Allowed chat IDs**: comma-separated numeric chat IDs allowed to
  start the workflow. Leave empty to accept any chat.
- **Commands**: comma-separated commands such as `/start, /help`.
  Leave empty to accept all messages.

## Example

[telegram-bot.json](../../../examples/telegram-bot.json) answers with an AI
model that remembers the chat, then sends the reply:

```json
{
  "id": "chat",
  "type": "trigger.telegram",
  "type_version": 1,
  "name": "Telegram message",
  "params": {
    "credential": "YOUR-TELEGRAM-CREDENTIAL-ID",
    "allowed_chats": "",
    "commands": ""
  }
}
```

See also the [Telegram step](../steps/telegram.md) for sending replies.
