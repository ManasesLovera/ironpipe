//! Long-polling loop for one Telegram bot credential.
//!
//! The poller reads the saved update position, calls `getUpdates`, hands each update
//! to an [`UpdateHandler`], and saves the next position only after the handler
//! returns success. Failed requests and failed saves retry with increasing delays.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use ironpipe_core::{Clock, async_trait};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::backoff::Backoff;
use super::client::{BotApi, TelegramError};

/// Default long-poll wait requested from Telegram.
const DEFAULT_LONG_POLL_SECONDS: u64 = 25;
/// Wait after an empty `getUpdates` answer before asking again.
const DEFAULT_IDLE_GAP_MS: u64 = 100;

/// Stores how far a bot credential has been processed.
#[async_trait]
pub trait OffsetStore: Send + Sync {
    /// The first update ID to request next for this bot credential, if any.
    ///
    /// `bot_id` is the numeric Telegram bot ID, so switching a credential to a
    /// different bot never reuses another bot's position.
    async fn load(&self, credential_id: &str, bot_id: &str) -> Result<Option<i64>, String>;

    /// Saves the first update ID to request next for this bot credential.
    async fn save(&self, credential_id: &str, bot_id: &str, offset: i64) -> Result<(), String>;
}

/// A temporary failure delivering an update.
///
/// The poller keeps the saved position and retries after a delay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerError {
    message: String,
}

impl HandlerError {
    /// Creates a transient handler failure. The message must not contain secrets.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for HandlerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HandlerError {}

/// Delivers one update to every matching workflow.
#[async_trait]
pub trait UpdateHandler: Send + Sync {
    /// Stores every run this update starts, then returns `Ok(())`.
    ///
    /// Returning [`HandlerError`] pauses the poller without saving the update
    /// position, so the update is delivered again. Updates that are duplicates or do
    /// not match must return `Ok(())` after doing nothing.
    async fn handle(&self, update: &Value) -> Result<(), HandlerError>;
}

/// Timing settings of a poller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollerConfig {
    /// Long-poll wait requested from Telegram.
    pub long_poll: Duration,
    /// Pause after an empty answer, so an idle loop does not run hot.
    pub idle_gap: Duration,
}

impl Default for PollerConfig {
    fn default() -> Self {
        Self {
            long_poll: Duration::from_secs(DEFAULT_LONG_POLL_SECONDS),
            idle_gap: Duration::from_millis(DEFAULT_IDLE_GAP_MS),
        }
    }
}

/// Polls one bot credential until cancelled.
pub struct Poller {
    api: BotApi,
    credential_id: String,
    handler: Arc<dyn UpdateHandler>,
    offsets: Arc<dyn OffsetStore>,
    clock: Arc<dyn Clock>,
    cancel: CancellationToken,
    config: PollerConfig,
}

impl Poller {
    /// Builds a poller for one bot credential.
    ///
    /// `credential_id` is used as the offset store key and in log lines; it is never
    /// the bot token.
    #[must_use]
    pub fn new(
        api: BotApi,
        credential_id: impl Into<String>,
        handler: Arc<dyn UpdateHandler>,
        offsets: Arc<dyn OffsetStore>,
        clock: Arc<dyn Clock>,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            api,
            credential_id: credential_id.into(),
            handler,
            offsets,
            clock,
            cancel,
            config: PollerConfig::default(),
        }
    }

    /// Uses custom timing settings.
    #[must_use]
    pub fn with_config(mut self, config: PollerConfig) -> Self {
        self.config = config;
        self
    }

    /// Runs until `cancel` fires.
    pub async fn run(self) {
        let mut backoff = Backoff::default();
        let Some(mut offset) = self.load_offset(&mut backoff).await else {
            return;
        };
        loop {
            if self.cancel.is_cancelled() {
                return;
            }
            match self
                .api
                .get_updates(offset, self.config.long_poll, &self.cancel)
                .await
            {
                Ok(updates) => {
                    backoff.reset();
                    if updates.is_empty() {
                        if !self.wait(self.config.idle_gap).await {
                            return;
                        }
                        continue;
                    }
                    for update in updates {
                        if self.cancel.is_cancelled() {
                            return;
                        }
                        let update_id = update.get("update_id").and_then(Value::as_i64);
                        match self.handler.handle(&update).await {
                            Ok(()) => {
                                let Some(update_id) = update_id else {
                                    continue;
                                };
                                let next = update_id.saturating_add(1);
                                if offset.is_some_and(|current| next <= current) {
                                    continue;
                                }
                                match self
                                    .offsets
                                    .save(&self.credential_id, self.api.bot_id(), next)
                                    .await
                                {
                                    Ok(()) => offset = Some(next),
                                    Err(message) => {
                                        let safe = self.api.redact(&message);
                                        let delay = backoff.next_delay().max(self.config.idle_gap);
                                        let deadline = self.deadline(delay);
                                        tracing::warn!(
                                            credential_id = %self.credential_id,
                                            wait_ms = millis(delay),
                                            error = %safe,
                                            "Could not save the Telegram update position; retrying."
                                        );
                                        if !self.wait_until(deadline).await {
                                            return;
                                        }
                                        break;
                                    }
                                }
                            }
                            Err(error) => {
                                let safe = self.api.redact(&error.to_string());
                                let delay = backoff.next_delay().max(self.config.idle_gap);
                                let deadline = self.deadline(delay);
                                tracing::warn!(
                                    credential_id = %self.credential_id,
                                    wait_ms = millis(delay),
                                    error = %safe,
                                    "A Telegram update could not be delivered to its workflows; retrying."
                                );
                                if !self.wait_until(deadline).await {
                                    return;
                                }
                                break;
                            }
                        }
                    }
                }
                Err(error) => {
                    if error.is_cancelled() || self.cancel.is_cancelled() {
                        return;
                    }
                    let delay = backoff.delay(error.retry_after()).max(self.config.idle_gap);
                    let deadline = self.deadline(delay);
                    self.log_failure(&error, delay);
                    if !self.wait_until(deadline).await {
                        return;
                    }
                }
            }
        }
    }

    async fn load_offset(&self, backoff: &mut Backoff) -> Option<Option<i64>> {
        loop {
            if self.cancel.is_cancelled() {
                return None;
            }
            match self
                .offsets
                .load(&self.credential_id, self.api.bot_id())
                .await
            {
                Ok(offset) => return Some(offset),
                Err(message) => {
                    let safe = self.api.redact(&message);
                    let delay = backoff.next_delay().max(self.config.idle_gap);
                    let deadline = self.deadline(delay);
                    tracing::warn!(
                        credential_id = %self.credential_id,
                        wait_ms = millis(delay),
                        error = %safe,
                        "Could not read the Telegram update position; retrying."
                    );
                    if !self.wait_until(deadline).await {
                        return None;
                    }
                }
            }
        }
    }

    fn log_failure(&self, error: &TelegramError, delay: Duration) {
        let safe = self.api.redact(&error.to_string());
        match error {
            TelegramError::Unauthorized
            | TelegramError::WebhookActive
            | TelegramError::OtherPoller
            | TelegramError::Conflict(_) => {
                tracing::error!(
                    credential_id = %self.credential_id,
                    wait_ms = millis(delay),
                    error = %safe,
                    "Telegram polling failed; retrying after a delay."
                );
            }
            TelegramError::RateLimited { .. } => {
                tracing::warn!(
                    credential_id = %self.credential_id,
                    wait_ms = millis(delay),
                    error = %safe,
                    "Telegram is rate limiting the poller; waiting before the next request."
                );
            }
            _ => {
                tracing::warn!(
                    credential_id = %self.credential_id,
                    wait_ms = millis(delay),
                    error = %safe,
                    "Telegram polling failed; reconnecting after a delay."
                );
            }
        }
    }

    fn deadline(&self, duration: Duration) -> Option<DateTime<Utc>> {
        let delta = TimeDelta::from_std(duration).unwrap_or_else(|_| TimeDelta::seconds(3600));
        self.clock.now().checked_add_signed(delta)
    }

    async fn wait(&self, duration: Duration) -> bool {
        if duration.is_zero() {
            return !self.cancel.is_cancelled();
        }
        self.wait_until(self.deadline(duration)).await
    }

    async fn wait_until(&self, deadline: Option<DateTime<Utc>>) -> bool {
        if self.cancel.is_cancelled() {
            return false;
        }
        let Some(deadline) = deadline else {
            return true;
        };
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => false,
            _ = self.clock.sleep_until(deadline) => true,
        }
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
