//! Small sliding-window rate limiter for public forms and chats.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock, PoisonError};

use chrono::{DateTime, Utc};

/// Most distinct buckets kept before old ones are pruned.
const MAX_BUCKETS: usize = 8_192;

fn buckets() -> &'static Mutex<HashMap<String, VecDeque<DateTime<Utc>>>> {
    static BUCKETS: OnceLock<Mutex<HashMap<String, VecDeque<DateTime<Utc>>>>> = OnceLock::new();
    BUCKETS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Reserves one request for `key` in a sliding window.
///
/// Returns the wait in seconds when the key already used all `limit` requests
/// during `window_secs`.
pub(crate) fn check(
    key: &str,
    limit: usize,
    window_secs: i64,
    now: DateTime<Utc>,
) -> Result<(), u64> {
    let window_secs = window_secs.max(1);
    let window = chrono::Duration::seconds(window_secs);
    let mut map = buckets().lock().unwrap_or_else(PoisonError::into_inner);
    if map.len() >= MAX_BUCKETS {
        map.retain(|_, queue| {
            while let Some(front) = queue.front() {
                if now.signed_duration_since(*front) >= window {
                    queue.pop_front();
                } else {
                    break;
                }
            }
            !queue.is_empty()
        });
        if map.len() >= MAX_BUCKETS {
            map.clear();
        }
    }
    let queue = map.entry(key.to_owned()).or_default();
    while let Some(front) = queue.front() {
        if now.signed_duration_since(*front) >= window {
            queue.pop_front();
        } else {
            break;
        }
    }
    if queue.len() >= limit {
        let oldest = queue.front().copied().unwrap_or(now);
        let elapsed = now.signed_duration_since(oldest).num_seconds().max(0);
        let remaining = (window_secs - elapsed).clamp(1, window_secs) as u64;
        return Err(remaining);
    }
    queue.push_back(now);
    Ok(())
}

/// Forgets the requests of one key after a success, such as a correct password.
pub(crate) fn clear(key: &str) {
    buckets()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(key);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_within_the_window_and_recovers_after_it() {
        let mut now = DateTime::from_timestamp(1_767_225_600, 0).expect("valid timestamp");
        let key = format!("test:{}", line!());
        for _ in 0..3 {
            assert!(check(&key, 3, 60, now).is_ok());
        }
        let wait = check(&key, 3, 60, now).expect_err("limited");
        assert_eq!(wait, 60);
        now += chrono::Duration::seconds(30);
        assert!(check(&key, 3, 60, now).is_err());
        now += chrono::Duration::seconds(31);
        assert!(check(&key, 3, 60, now).is_ok());
        clear(&key);
        assert!(check(&key, 3, 60, now).is_ok());
        assert!(check(&key, 3, 60, now).is_ok());
        assert!(check(&key, 3, 60, now).is_ok());
    }
}
