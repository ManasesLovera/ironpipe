use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tokio::sync::watch;

use crate::Clock;

/// A clock that moves only when told to. Sleepers wake when it reaches their deadline.
#[derive(Debug)]
pub struct FakeClock {
    time: watch::Sender<DateTime<Utc>>,
}

impl FakeClock {
    /// A clock showing `start`.
    #[must_use]
    pub fn new(start: DateTime<Utc>) -> Self {
        Self {
            time: watch::Sender::new(start),
        }
    }

    /// Jumps to a time, forwards or backwards.
    pub fn set(&self, time: DateTime<Utc>) {
        self.time.send_replace(time);
    }

    /// Moves forwards.
    pub fn advance(&self, by: Duration) {
        self.time
            .send_modify(|time| *time += chrono::TimeDelta::from_std(by).expect("small step"));
    }
}

impl Default for FakeClock {
    /// Starts at 2026-01-01T00:00:00Z.
    fn default() -> Self {
        Self::new(DateTime::from_timestamp(1_767_225_600, 0).expect("valid timestamp"))
    }
}

#[async_trait]
impl Clock for FakeClock {
    fn now(&self) -> DateTime<Utc> {
        *self.time.borrow()
    }

    async fn sleep_until(&self, deadline: DateTime<Utc>) {
        // The sender lives as long as `self`, so waiting cannot fail.
        let _ = self
            .time
            .subscribe()
            .wait_for(|time| *time >= deadline)
            .await;
    }
}
