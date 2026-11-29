//! Guardrails: loop and artifact detection, tool call checks and auto-correction.
//!
//! Cheap detectors find problems and raise an [`Incident`]; the runtime
//! asks [`recovery_for`] or [`plan_recovery`] what to do about it.

pub mod compaction;
pub mod fixer;
pub mod guard;
pub mod incident;
pub mod memory_guard;
pub mod stats;
pub mod stream;

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, RwLock};

use chrono::{DateTime, Utc};
use oshi_core::config::WatcherConfig;
use oshi_core::ids::ChatId;
use serde::{Deserialize, Serialize};

pub use compaction::CompactionGuard;
pub use fixer::{
    Correction, FixError, FixedCall, correction_notice, fix_tool_call, normalize_ident,
};
pub use guard::{ToolGuard, ToolVerdict, fingerprint};
pub use incident::{
    Incident, IncidentKind, Recovery, plan_recovery, recovery_for, truncation_point,
};
pub use memory_guard::{check_items, check_rewrite};
pub use stats::CorrectionStats;
pub use stream::{StreamMonitor, artifact_score, detect_loop, find_template_leak};

/// Incidents kept in memory for the diagnostics view.
const INCIDENT_BUFFER: usize = 200;
/// Mistakes seen this often become a standing reminder.
const REMINDER_MIN_COUNT: u32 = 2;

/// One recorded incident.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncidentRecord {
    pub at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    pub incident: Incident,
}

#[derive(Debug, Default)]
struct Inner {
    incidents: VecDeque<IncidentRecord>,
    compaction: CompactionGuard,
    stats: CorrectionStats,
}

/// Shared watcher state for the whole engine. Per-session guards and
/// stream monitors are created from it.
#[derive(Debug)]
pub struct Watcher {
    cfg: RwLock<WatcherConfig>,
    inner: Mutex<Inner>,
}

impl Watcher {
    pub fn new(cfg: WatcherConfig) -> Self {
        Self {
            cfg: RwLock::new(cfg),
            inner: Mutex::new(Inner::default()),
        }
    }

    pub fn config(&self) -> WatcherConfig {
        self.cfg.read().map(|c| c.clone()).unwrap_or_default()
    }

    /// Replaces the config. Incidents, compaction history and correction
    /// stats stay. Guards and monitors made before keep their copy.
    pub fn set_config(&self, cfg: WatcherConfig) {
        if let Ok(mut c) = self.cfg.write() {
            *c = cfg;
        }
    }

    fn enabled(&self) -> bool {
        self.cfg.read().map(|c| c.enabled).unwrap_or(true)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A fresh tool guard for one chat session.
    pub fn tool_guard(&self) -> ToolGuard {
        ToolGuard::new(&self.config())
    }

    /// A fresh monitor for one streamed reply.
    pub fn stream_monitor(&self) -> StreamMonitor {
        StreamMonitor::new(&self.config())
    }

    /// Asks to compact `chat` now. Does not record the incident on refusal.
    pub fn allow_compaction(&self, chat: ChatId, now: DateTime<Utc>) -> Result<(), Incident> {
        let cfg = self.config();
        self.lock().compaction.allow(chat, now, &cfg)
    }

    /// Validates a memory rewrite. Always passes when the watcher is disabled.
    pub fn check_rewrite(&self, old: &str, new: &str, max_chars: usize) -> Result<(), Incident> {
        if !self.enabled() {
            return Ok(());
        }
        check_rewrite(old, new, max_chars)
    }

    /// Validates new memory items. Always passes when the watcher is disabled.
    pub fn check_items(&self, items: &[String]) -> Vec<Incident> {
        if !self.enabled() {
            return Vec::new();
        }
        check_items(items)
    }

    /// Logs an incident and keeps it in the ring buffer of the last 200.
    pub fn record(&self, incident: Incident, chat: Option<ChatId>, now: DateTime<Utc>) {
        tracing::warn!(kind = incident.kind.as_str(), chat = ?chat, detail = %incident.detail, "watcher incident");
        let mut inner = self.lock();
        if inner.incidents.len() >= INCIDENT_BUFFER {
            inner.incidents.pop_front();
        }
        inner.incidents.push_back(IncidentRecord {
            at: now,
            chat_id: chat,
            incident,
        });
    }

    /// The newest `limit` incidents, newest first.
    pub fn recent(&self, limit: usize) -> Vec<IncidentRecord> {
        self.lock()
            .incidents
            .iter()
            .rev()
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn note_corrections(&self, tool: &str, corrections: &[Correction]) {
        if corrections.is_empty() {
            return;
        }
        self.lock().stats.record(tool, corrections);
    }

    /// Standing reminders for the system prompt about repeated mistakes.
    pub fn reminders(&self) -> Vec<String> {
        self.lock().stats.reminders(REMINDER_MIN_COUNT)
    }

    /// Copy of the correction stats, for persistence.
    pub fn stats_snapshot(&self) -> CorrectionStats {
        self.lock().stats.clone()
    }

    /// Replaces the correction stats with persisted ones.
    pub fn restore_stats(&self, stats: CorrectionStats) {
        self.lock().stats = stats;
    }

    pub fn clear_tool_stats(&self, tool: &str) {
        self.lock().stats.clear_tool(tool);
    }
}
