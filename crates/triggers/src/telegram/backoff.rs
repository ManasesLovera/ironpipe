//! Increasing delays between failed poller requests.

use std::time::Duration;

/// Smallest delay between retries.
const INITIAL_SECONDS: u64 = 1;
/// Largest delay between retries.
const MAX_SECONDS: u64 = 60;
/// Largest `retry_after` Telegram may ask for; longer waits are clamped.
const MAX_RETRY_AFTER_SECONDS: u64 = 3600;

/// Exponential backoff that resets after a successful request.
#[derive(Debug, Clone)]
pub struct Backoff {
    failures: u32,
    initial: Duration,
    max: Duration,
    max_retry_after: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            failures: 0,
            initial: Duration::from_secs(INITIAL_SECONDS),
            max: Duration::from_secs(MAX_SECONDS),
            max_retry_after: Duration::from_secs(MAX_RETRY_AFTER_SECONDS),
        }
    }
}

impl Backoff {
    /// A backoff that starts at `initial` and never waits more than `max` for a
    /// failure. A Telegram `retry_after` is used as given, up to `max_retry_after`.
    #[must_use]
    pub fn new(initial: Duration, max: Duration, max_retry_after: Duration) -> Self {
        Self {
            failures: 0,
            initial,
            max,
            max_retry_after,
        }
    }

    /// Clears the failure count after a successful request.
    pub fn reset(&mut self) {
        self.failures = 0;
    }

    /// The next failure delay, doubling on every call up to the maximum.
    pub fn next_delay(&mut self) -> Duration {
        let shift = self.failures.min(20);
        let multiplier = 1u32.checked_shl(shift).unwrap_or(u32::MAX);
        let delay = self
            .initial
            .checked_mul(multiplier)
            .unwrap_or(self.max)
            .min(self.max);
        self.failures = self.failures.saturating_add(1);
        delay
    }

    /// The delay to honour a Telegram `retry_after`, or the next failure delay when
    /// Telegram did not ask for a specific wait.
    pub fn delay(&mut self, retry_after: Option<Duration>) -> Duration {
        match retry_after {
            Some(wait) => wait.min(self.max_retry_after),
            None => self.next_delay(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_up_to_the_max_and_resets() {
        let mut backoff = Backoff::new(
            Duration::from_secs(1),
            Duration::from_secs(5),
            Duration::from_secs(60),
        );
        let delays: Vec<u64> = (0..5)
            .map(|_| backoff.next_delay().as_secs())
            .collect();
        assert_eq!(delays, [1, 2, 4, 5, 5]);
        backoff.reset();
        assert_eq!(backoff.next_delay(), Duration::from_secs(1));
    }

    #[test]
    fn honours_retry_after_with_a_cap() {
        let mut backoff = Backoff::new(
            Duration::from_secs(1),
            Duration::from_secs(5),
            Duration::from_secs(60),
        );
        assert_eq!(
            backoff.delay(Some(Duration::from_secs(30))),
            Duration::from_secs(30)
        );
        assert_eq!(
            backoff.delay(Some(Duration::from_secs(9999))),
            Duration::from_secs(60)
        );
        assert_eq!(backoff.delay(None), Duration::from_secs(1));
    }
}
