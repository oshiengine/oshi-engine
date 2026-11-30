//! Counts failed attempts per key (a username, a client address) in a
//! sliding window. Time comes in as `now`, so tests can run it on a
//! manual clock.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};

/// Keys kept before old ones are dropped.
const MAX_KEYS: usize = 10_000;

#[derive(Default)]
pub struct RateLimiter {
    fails: Mutex<HashMap<String, VecDeque<DateTime<Utc>>>>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seconds until `key` may try again, or `None` while it has fewer
    /// than `max` failures within `window`.
    pub fn blocked_for(
        &self,
        key: &str,
        max: u32,
        window: Duration,
        now: DateTime<Utc>,
    ) -> Option<i64> {
        let mut map = self.fails.lock().ok()?;
        let list = map.get_mut(key)?;
        while list.front().is_some_and(|t| now - *t >= window) {
            list.pop_front();
        }
        if list.len() < max.max(1) as usize {
            return None;
        }
        let oldest = *list.front()?;
        Some((window - (now - oldest)).num_seconds().max(1))
    }

    /// Records a failure.
    pub fn fail(&self, key: &str, window: Duration, now: DateTime<Utc>) {
        let Ok(mut map) = self.fails.lock() else {
            return;
        };
        if map.len() >= MAX_KEYS {
            map.retain(|_, l| l.back().is_some_and(|t| now - *t < window));
        }
        let list = map.entry(key.to_string()).or_default();
        list.push_back(now);
        // A key never needs more entries than the largest sensible limit.
        while list.len() > 1000 {
            list.pop_front();
        }
    }

    /// Takes back the latest failure of `key`: an attempt counted in
    /// advance that turned out right.
    pub fn undo(&self, key: &str) {
        if let Ok(mut map) = self.fails.lock()
            && let Some(list) = map.get_mut(key)
        {
            list.pop_back();
            if list.is_empty() {
                map.remove(key);
            }
        }
    }

    /// Forgets the failures of `key`, e.g. after a successful login.
    pub fn clear(&self, key: &str) {
        if let Ok(mut map) = self.fails.lock() {
            map.remove(key);
        }
    }
}
