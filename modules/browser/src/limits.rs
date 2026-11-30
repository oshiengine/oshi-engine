//! Sliding-window rate limits per user and for the whole module.
//!
//! Every accepted tool call is one entry. The state is plain JSON so it
//! can be kept in the module data directory and survive restarts.

use std::collections::{BTreeMap, VecDeque};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

pub const HOUR: i64 = 3600;
pub const DAY: i64 = 86_400;
pub const MINUTE: i64 = 60;

/// Limits for one user. `None` means no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UserLimits {
    pub per_hour: Option<u32>,
    pub per_day: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    Hour,
    Day,
    /// All users together, per minute.
    Global,
}

/// Why a call was refused and when the next one fits. `retry_at` is
/// `None` when the limit is zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blocked {
    pub window: Window,
    pub retry_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RateLimiter {
    /// Unix seconds of accepted calls in the last day, oldest first.
    #[serde(default)]
    users: BTreeMap<String, VecDeque<i64>>,
    /// Unix seconds of accepted calls in the last minute.
    #[serde(default)]
    global: VecDeque<i64>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads a saved state; anything unreadable starts empty.
    pub fn from_json(raw: &str) -> Self {
        let mut s: Self = serde_json::from_str(raw).unwrap_or_default();
        for q in s.users.values_mut() {
            q.make_contiguous().sort_unstable();
        }
        s.global.make_contiguous().sort_unstable();
        s
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }

    /// Drops entries that no window can see any more.
    pub fn prune(&mut self, now: DateTime<Utc>) {
        let t = now.timestamp();
        for q in self.users.values_mut() {
            while q.front().is_some_and(|&x| x <= t - DAY) {
                q.pop_front();
            }
        }
        self.users.retain(|_, q| !q.is_empty());
        while self.global.front().is_some_and(|&x| x <= t - MINUTE) {
            self.global.pop_front();
        }
    }

    /// Calls `user` made within the last `window` seconds.
    pub fn used(&self, user: &str, window: i64, now: DateTime<Utc>) -> usize {
        let t = now.timestamp();
        self.users
            .get(user)
            .map(|q| q.iter().filter(|&&x| x > t - window).count())
            .unwrap_or(0)
    }

    /// Records a call when every limit allows it.
    pub fn try_acquire(
        &mut self,
        user: &str,
        limits: UserLimits,
        global_per_minute: Option<u32>,
        now: DateTime<Utc>,
    ) -> Result<(), Blocked> {
        self.prune(now);
        let t = now.timestamp();
        let empty = VecDeque::new();
        let mine = self.users.get(user).unwrap_or(&empty);
        if let Some(limit) = limits.per_day {
            check(mine, limit, DAY, t, Window::Day)?;
        }
        if let Some(limit) = limits.per_hour {
            check(mine, limit, HOUR, t, Window::Hour)?;
        }
        if let Some(limit) = global_per_minute {
            check(&self.global, limit, MINUTE, t, Window::Global)?;
        }
        self.users.entry(user.to_string()).or_default().push_back(t);
        self.global.push_back(t);
        Ok(())
    }
}

/// `Ok` while fewer than `limit` entries are inside the window. Otherwise
/// the next call fits once enough of the oldest ones have left it.
fn check(q: &VecDeque<i64>, limit: u32, window: i64, t: i64, kind: Window) -> Result<(), Blocked> {
    let inside: Vec<i64> = q.iter().copied().filter(|&x| x > t - window).collect();
    if inside.len() < limit as usize {
        return Ok(());
    }
    let retry_at = if limit == 0 {
        None
    } else {
        let oldest_needed = inside[inside.len() - limit as usize];
        DateTime::from_timestamp(oldest_needed + window, 0)
    };
    Err(Blocked {
        window: kind,
        retry_at,
    })
}

/// "about 25 minutes", "about 3 hours": how long until `at`.
pub fn wait_text(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let left = (at - now).max(Duration::zero());
    let mins = (left.num_seconds() + 59) / 60;
    if mins <= 1 {
        "about a minute".into()
    } else if mins < 90 {
        format!("about {mins} minutes")
    } else {
        let hours = (mins + 30) / 60;
        format!("about {hours} hours")
    }
}
