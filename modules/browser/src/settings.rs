//! Module settings, as stored by the engine (`oshi-module.toml` has the
//! schema and the same defaults).

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::limits::UserLimits;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    #[default]
    Searxng,
    Brave,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SafeSearch {
    Off,
    #[default]
    Moderate,
    Strict,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub search_backend: Backend,
    pub searxng_url: String,
    pub brave_api_key: String,
    /// Language code for results, e.g. `en` or `it`. Empty: the backend decides.
    pub search_language: String,
    pub safe_search: SafeSearch,
    pub max_results: u32,
    pub max_page_chars: u32,
    pub max_download_kb: u32,
    pub fetch_timeout_secs: u32,
    /// Chrome DevTools endpoint of a headless browser, e.g. `http://browser:9222`.
    pub render_url: String,
    pub render_timeout_secs: u32,
    pub allow_private_hosts: Vec<String>,
    pub per_user_per_hour: u32,
    pub per_user_per_day: u32,
    pub global_per_minute: u32,
    pub max_concurrent: u32,
    /// User id to `"per_hour/per_day"`, a number (per hour) or
    /// `{"per_hour", "per_day"}`.
    pub user_limits: BTreeMap<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            search_backend: Backend::Searxng,
            searxng_url: "http://searxng:8080".into(),
            brave_api_key: String::new(),
            search_language: String::new(),
            safe_search: SafeSearch::Moderate,
            max_results: 5,
            max_page_chars: 6000,
            max_download_kb: 3072,
            fetch_timeout_secs: 10,
            render_url: String::new(),
            render_timeout_secs: 12,
            allow_private_hosts: Vec::new(),
            per_user_per_hour: 30,
            per_user_per_day: 200,
            global_per_minute: 20,
            max_concurrent: 2,
            user_limits: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// Limits for one user: the override from `user_limits` where it sets
    /// a value, else the defaults. 0 means no limit in both places; the
    /// way to keep someone off the internet is the `browser` feature.
    pub fn limits_for(&self, user: &str) -> UserLimits {
        let (h, d) = self
            .user_limits
            .get(user)
            .map(parse_override)
            .unwrap_or((None, None));
        let pick = |o: Option<u32>, base: u32| {
            let n = o.unwrap_or(base);
            (n > 0).then_some(n)
        };
        UserLimits {
            per_hour: pick(h, self.per_user_per_hour),
            per_day: pick(d, self.per_user_per_day),
        }
    }

    pub fn global_limit(&self) -> Option<u32> {
        (self.global_per_minute > 0).then_some(self.global_per_minute)
    }

    pub fn max_results(&self) -> usize {
        self.max_results.clamp(1, 10) as usize
    }

    pub fn max_page_chars(&self) -> usize {
        self.max_page_chars.clamp(500, 40_000) as usize
    }

    pub fn max_download_bytes(&self) -> usize {
        self.max_download_kb.clamp(64, 20_480) as usize * 1024
    }

    pub fn fetch_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.fetch_timeout_secs.clamp(2, 20) as u64)
    }

    pub fn render_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.render_timeout_secs.clamp(3, 20) as u64)
    }

    pub fn max_concurrent(&self) -> usize {
        self.max_concurrent.clamp(1, 8) as usize
    }
}

/// `"60/400"`, `"60"`, `60` or `{"per_hour": 60, "per_day": 400}`.
pub fn parse_override(v: &Value) -> (Option<u32>, Option<u32>) {
    let num = |v: &Value| -> Option<u32> {
        match v {
            Value::Number(n) => n.as_u64().map(|n| n.min(u32::MAX as u64) as u32),
            Value::String(s) if !s.trim().is_empty() => s.trim().parse().ok(),
            _ => None,
        }
    };
    match v {
        Value::Object(o) => (
            o.get("per_hour").and_then(num),
            o.get("per_day").and_then(num),
        ),
        Value::String(s) => match s.split_once('/') {
            Some((h, d)) => (num(&Value::String(h.into())), num(&Value::String(d.into()))),
            None => (num(v), None),
        },
        Value::Number(_) => (num(v), None),
        _ => (None, None),
    }
}
