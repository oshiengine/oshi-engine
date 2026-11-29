//! Rate limit for context compaction, per chat.

use std::collections::{HashMap, VecDeque};

use chrono::{DateTime, Duration, Utc};
use oshi_core::config::WatcherConfig;
use oshi_core::ids::ChatId;

use crate::incident::{Incident, IncidentKind};

/// Remembers recent compactions and refuses ones that come too often.
#[derive(Debug, Clone, Default)]
pub struct CompactionGuard {
    history: HashMap<ChatId, VecDeque<DateTime<Utc>>>,
}

impl CompactionGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a compaction for `chat` at `now`, or refuses it when it comes
    /// sooner than `min_compaction_interval_secs` after the last one or
    /// would exceed `max_compactions_per_hour`.
    pub fn allow(
        &mut self,
        chat: ChatId,
        now: DateTime<Utc>,
        cfg: &WatcherConfig,
    ) -> Result<(), Incident> {
        let hour_ago = now - Duration::hours(1);
        let entry = self.history.entry(chat).or_default();
        while entry.front().is_some_and(|t| *t < hour_ago) {
            entry.pop_front();
        }
        if cfg.enabled {
            if let Some(last) = entry.back() {
                let since = (now - *last).num_seconds().max(0) as u64;
                if since < cfg.min_compaction_interval_secs {
                    return Err(Incident::new(
                        IncidentKind::CompactionSpam,
                        format!(
                            "compaction {since}s after the previous one, minimum is {}s",
                            cfg.min_compaction_interval_secs
                        ),
                    ));
                }
            }
            if cfg.max_compactions_per_hour > 0
                && entry.len() as u32 >= cfg.max_compactions_per_hour
            {
                return Err(Incident::new(
                    IncidentKind::CompactionSpam,
                    format!(
                        "{} compactions in the last hour, limit is {}",
                        entry.len(),
                        cfg.max_compactions_per_hour
                    ),
                ));
            }
        }
        entry.push_back(now);
        Ok(())
    }

    /// Drops a chat's history, e.g. when its session ends.
    pub fn forget(&mut self, chat: ChatId) {
        self.history.remove(&chat);
    }
}
