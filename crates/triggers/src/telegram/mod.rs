//! Telegram long polling.
//!
//! - [`BotApi`] calls the Bot API without ever putting the bot token in an error or
//!   log line.
//! - [`IncomingMessage`] turns an update into a workflow item with a stable session
//!   ID per chat, and [`TriggerFilters`] applies allowed chat IDs and commands.
//! - [`Poller`] runs one long-polling loop per bot token, saving the update position
//!   only after the handler stored the runs and retrying failed requests with
//!   increasing delays.

mod backoff;
mod client;
mod poller;
mod update;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub use backoff::Backoff;
pub use client::{BotApi, DEFAULT_API_BASE, TelegramError, bot_id_from_token, default_api_base};
pub use poller::{HandlerError, OffsetStore, Poller, PollerConfig, UpdateHandler};
pub use update::{IncomingMessage, ParsedCommand, TriggerFilters, parse_command};
