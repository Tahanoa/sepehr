// Author: ahura
use chrono::{DateTime, Duration, Utc};
use dashmap::DashMap;

pub struct LoginRateLimiter {
    max_attempts: u32,
    window: Duration,
    buckets: DashMap<String, (u32, DateTime<Utc>)>,
}

impl LoginRateLimiter {
    #[must_use]
    pub fn new(max_attempts: u32, window_secs: i64) -> Self {
        Self {
            max_attempts: max_attempts.max(1),
            window: Duration::seconds(window_secs.max(1)),
            buckets: DashMap::new(),
        }
    }

    /// Returns `true` when the request is allowed, or `false` when rate-limited.
    pub fn check_and_increment(&self, key: &str, now: DateTime<Utc>) -> bool {
        let mut entry = self
            .buckets
            .entry(key.to_owned())
            .or_insert((0, now + self.window));

        if entry.1 <= now {
            *entry = (1, now + self.window);
            return true;
        }

        if entry.0 >= self.max_attempts {
            return false;
        }

        entry.0 += 1;
        true
    }
}
