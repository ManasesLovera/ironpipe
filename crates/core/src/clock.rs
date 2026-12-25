use std::{fmt, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, Utc};

/// The source of wall-clock time, injected so tests never depend on real time.
#[async_trait]
pub trait Clock: fmt::Debug + Send + Sync {
    /// The current time.
    fn now(&self) -> DateTime<Utc>;

    /// Completes once [`Clock::now`] is at or after `deadline`.
    async fn sleep_until(&self, deadline: DateTime<Utc>);
}

/// The operating system's clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

#[async_trait]
impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }

    /// Checks the clock at least once a minute, so a changed system clock is noticed.
    async fn sleep_until(&self, deadline: DateTime<Utc>) {
        while let Ok(left) = (deadline - self.now()).to_std() {
            if left.is_zero() {
                break;
            }
            tokio::time::sleep(left.min(Duration::from_secs(60))).await;
        }
    }
}
