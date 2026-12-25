//! Normalizing Telegram updates into workflow items and matching trigger filters.

use ironpipe_core::{Item, JsonMap};
use serde_json::{Value, json};

/// A Telegram message extracted from an update.
#[derive(Debug, Clone, PartialEq)]
pub struct IncomingMessage {
    /// Update that carried the message.
    pub update_id: i64,
    /// Message in the chat.
    pub message_id: i64,
    /// Chat.
    pub chat_id: i64,
    /// `private`, `group`, `supergroup`, or `channel`.
    pub chat_type: Option<String>,
    /// Title of a group or channel.
    pub chat_title: Option<String>,
    /// Sender's user ID.
    pub user_id: Option<i64>,
    /// Sender's username, without `@`.
    pub username: Option<String>,
    /// Sender's first name.
    pub first_name: Option<String>,
    /// Sender's last name.
    pub last_name: Option<String>,
    /// Message time, as a Unix timestamp.
    pub date: Option<i64>,
    /// Message text.
    pub text: Option<String>,
    /// Caption of a media message.
    pub caption: Option<String>,
    /// Parsed command, when the text starts with one.
    pub command: Option<ParsedCommand>,
    /// The Telegram `message` object as received.
    pub raw_message: Value,
}

/// A slash command such as `/start` with its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCommand {
    /// Command name without the slash or `@bot` suffix, lowercased.
    pub name: String,
    /// Text after the command, without leading spaces.
    pub args: String,
}

impl IncomingMessage {
    /// Reads a `message` update. Returns `None` for updates without a message.
    #[must_use]
    pub fn from_update(update: &Value) -> Option<Self> {
        let update_id = update.get("update_id")?.as_i64()?;
        let message = update.get("message")?;
        if !message.is_object() {
            return None;
        }
        let message_id = message.get("message_id")?.as_i64()?;
        let chat = message.get("chat")?;
        let chat_id = chat.get("id")?.as_i64()?;
        let chat_type = text_field(chat, "type");
        let chat_title = text_field(chat, "title");
        let from = message.get("from");
        let user_id = from.and_then(|user| user.get("id")).and_then(Value::as_i64);
        let username = from.and_then(|user| text_field(user, "username"));
        let first_name = from.and_then(|user| text_field(user, "first_name"));
        let last_name = from.and_then(|user| text_field(user, "last_name"));
        let date = message.get("date").and_then(Value::as_i64);
        let text = text_field(message, "text");
        let caption = text_field(message, "caption");
        let command = text.as_deref().and_then(parse_command);
        Some(Self {
            update_id,
            message_id,
            chat_id,
            chat_type,
            chat_title,
            user_id,
            username,
            first_name,
            last_name,
            date,
            text,
            caption,
            command,
            raw_message: message.clone(),
        })
    }

    /// Stable session ID for this chat, for AI memory.
    #[must_use]
    pub fn session_id(&self) -> String {
        format!("telegram:{}", self.chat_id)
    }

    /// Whether the text starts with a slash command.
    #[must_use]
    pub fn is_command(&self) -> bool {
        self.text
            .as_deref()
            .is_some_and(|text| text.starts_with('/'))
    }

    /// The workflow item this message becomes.
    #[must_use]
    pub fn item(&self) -> Item {
        let command = self.command.as_ref();
        let map: JsonMap = json!({
            "update_id": self.update_id,
            "message_id": self.message_id,
            "chat_id": self.chat_id,
            "chat_type": self.chat_type,
            "chat_title": self.chat_title,
            "user_id": self.user_id,
            "username": self.username,
            "first_name": self.first_name,
            "last_name": self.last_name,
            "date": self.date,
            "text": self.text,
            "caption": self.caption,
            "is_command": self.is_command(),
            "command": command.map(|command| command.name.as_str()),
            "command_args": command.map(|command| command.args.as_str()),
            "session": self.session_id(),
            "message": self.raw_message,
        })
        .as_object()
        .cloned()
        .unwrap_or_default();
        Item::new(map)
    }
}

fn text_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Parses `/command@bot args` from `text`.
///
/// Returns `None` when the text does not start with a slash command or the command
/// name is empty.
#[must_use]
pub fn parse_command(text: &str) -> Option<ParsedCommand> {
    let rest = text.strip_prefix('/')?;
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let token = &rest[..end];
    if token.is_empty() && end == 0 {
        return None;
    }
    let name = token.split('@').next().unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    let args = rest[end..].trim_start().to_owned();
    Some(ParsedCommand {
        name: name.to_ascii_lowercase(),
        args,
    })
}

/// Which messages a `trigger.telegram` step accepts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TriggerFilters {
    allowed_chats: Option<Vec<i64>>,
    commands: Option<Vec<String>>,
}

impl TriggerFilters {
    /// Parses the comma-separated `allowed_chats` and `commands` trigger parameters.
    ///
    /// An empty parameter accepts everything. A non-empty `allowed_chats` with no
    /// valid chat IDs accepts nothing, matching the published validation.
    #[must_use]
    pub fn new(allowed_chats: &str, commands: &str) -> Self {
        let allowed_chats = if allowed_chats.trim().is_empty() {
            None
        } else {
            Some(
                allowed_chats
                    .split(',')
                    .filter_map(|part| part.trim().parse::<i64>().ok())
                    .collect(),
            )
        };
        let commands = if commands.trim().is_empty() {
            None
        } else {
            Some(
                commands
                    .split(',')
                    .map(|part| {
                        let trimmed = part.trim().trim_start_matches('/');
                        trimmed
                            .split('@')
                            .next()
                            .unwrap_or_default()
                            .to_ascii_lowercase()
                    })
                    .filter(|command| !command.is_empty())
                    .collect(),
            )
        };
        Self {
            allowed_chats,
            commands,
        }
    }

    /// Reads the filters from a trigger step's parameters.
    #[must_use]
    pub fn from_params(params: &Value) -> Self {
        let allowed_chats = params
            .get("allowed_chats")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let commands = params
            .get("commands")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Self::new(allowed_chats, commands)
    }

    /// Whether a message passes both filters.
    #[must_use]
    pub fn matches(&self, message: &IncomingMessage) -> bool {
        let chat_matches = match &self.allowed_chats {
            None => true,
            Some(chats) => chats.contains(&message.chat_id),
        };
        if !chat_matches {
            return false;
        }
        match &self.commands {
            None => true,
            Some(commands) => message
                .command
                .as_ref()
                .is_some_and(|command| commands.contains(&command.name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update() -> Value {
        json!({
            "update_id": 100,
            "message": {
                "message_id": 7,
                "date": 1_700_000_000,
                "chat": { "id": -100123, "type": "supergroup", "title": "Team" },
                "from": { "id": 42, "is_bot": false, "first_name": "Ana", "username": "ana" },
                "text": "/Start@IronBot hello world"
            }
        })
    }

    #[test]
    fn extracts_message_fields_and_session() {
        let message = IncomingMessage::from_update(&update()).expect("message");
        assert_eq!(message.update_id, 100);
        assert_eq!(message.message_id, 7);
        assert_eq!(message.chat_id, -100123);
        assert_eq!(message.chat_type.as_deref(), Some("supergroup"));
        assert_eq!(message.chat_title.as_deref(), Some("Team"));
        assert_eq!(message.user_id, Some(42));
        assert_eq!(message.username.as_deref(), Some("ana"));
        assert_eq!(message.session_id(), "telegram:-100123");
        assert!(message.is_command());
        let command = message.command.as_ref().expect("command");
        assert_eq!(command.name, "start");
        assert_eq!(command.args, "hello world");

        let item = message.item();
        assert_eq!(item.json["session"], "telegram:-100123");
        assert_eq!(item.json["text"], "/Start@IronBot hello world");
        assert_eq!(item.json["command"], "start");
        assert_eq!(item.json["command_args"], "hello world");
        assert_eq!(item.json["is_command"], true);
        assert_eq!(item.json["username"], "ana");
        assert_eq!(item.json["message"]["message_id"], 7);
    }

    #[test]
    fn non_message_updates_are_ignored() {
        assert!(IncomingMessage::from_update(&json!({ "update_id": 1 })).is_none());
        assert!(
            IncomingMessage::from_update(&json!({
                "update_id": 1,
                "edited_message": { "message_id": 1, "chat": { "id": 1 } }
            }))
            .is_none()
        );
        assert!(
            IncomingMessage::from_update(&json!({
                "update_id": 1,
                "message": { "message_id": 1, "chat": { "id": 1 } }
            }))
            .is_some()
        );
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse_command("/start").unwrap().name, "start");
        assert_eq!(parse_command("/START@Bot").unwrap().name, "start");
        assert_eq!(parse_command("/echo a b").unwrap().args, "a b");
        assert!(parse_command("hello /start").is_none());
        assert!(parse_command("/").is_none());
        assert!(parse_command("").is_none());
    }

    #[test]
    fn filters_by_chat_and_command() {
        let message = IncomingMessage::from_update(&update()).expect("message");
        assert!(TriggerFilters::from_params(&json!({})).matches(&message));
        assert!(
            TriggerFilters::from_params(&json!({ "allowed_chats": "-100123, 5" }))
                .matches(&message)
        );
        assert!(!TriggerFilters::from_params(&json!({ "allowed_chats": "5" })).matches(&message));
        assert!(
            TriggerFilters::from_params(&json!({ "commands": "/start, /help" })).matches(&message)
        );
        assert!(TriggerFilters::from_params(&json!({ "commands": "START" })).matches(&message));
        assert!(!TriggerFilters::from_params(&json!({ "commands": "/help" })).matches(&message));
        // A non-empty chat list with no valid IDs must not match everything.
        assert!(
            !TriggerFilters::from_params(&json!({ "allowed_chats": "nope" })).matches(&message)
        );
    }

    #[test]
    fn plain_text_does_not_match_command_filter() {
        let text_update = json!({
            "update_id": 2,
            "message": {
                "message_id": 8,
                "chat": { "id": 5, "type": "private" },
                "text": "hello"
            }
        });
        let message = IncomingMessage::from_update(&text_update).expect("message");
        assert!(!message.is_command());
        assert!(message.command.is_none());
        assert!(TriggerFilters::new("", "").matches(&message));
        assert!(!TriggerFilters::new("", "/start").matches(&message));
    }
}
