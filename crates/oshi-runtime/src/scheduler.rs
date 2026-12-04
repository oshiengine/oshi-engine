//! Reply scheduler.
//!
//! She answers one chat at a time. Pending work waits here as jobs; the
//! worker always takes the ready job with the highest priority. Priority
//! comes from how much she likes the person, plus an ageing bonus so
//! nobody waits forever.
//!
//! A job is ready when its `not_before` time has passed, or earlier when
//! it waits for presence and she comes online on that platform.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use oshi_core::ids::{ChatId, UserId};
use oshi_core::platform::Platform;
use oshi_life::InitiativeReason;
use tokio::sync::Notify;

#[derive(Debug, Clone, PartialEq)]
pub enum JobKind {
    /// Answer new messages in a chat.
    Reply,
    /// Start a conversation with a user.
    Initiative {
        user_id: UserId,
        reason: InitiativeReason,
    },
    /// Say goodbye before going offline.
    Goodbye { reason: String, back: String },
    /// Write back as promised after saying she was busy at `said_at`.
    /// `from` is the first message she put off.
    CheckBack {
        user_id: Option<UserId>,
        said_at: DateTime<Utc>,
        from: Option<DateTime<Utc>>,
    },
}

#[derive(Debug, Clone)]
pub struct Job {
    /// Reply and goodbye jobs target a chat. Initiative jobs pick one when they run.
    pub chat_id: Option<ChatId>,
    pub platform: Option<Platform>,
    pub kind: JobKind,
    pub priority: f32,
    pub created_at: DateTime<Utc>,
    pub not_before: DateTime<Utc>,
    /// Start as soon as she is online on `platform`, even before `not_before`.
    pub on_presence: bool,
}

impl Job {
    fn key(&self) -> String {
        match (&self.kind, self.chat_id) {
            // A check-back is the reply she promised, so it takes the reply's place.
            (JobKind::Reply | JobKind::CheckBack { .. }, Some(c)) => format!("reply:{c}"),
            (JobKind::Goodbye { .. }, Some(c)) => format!("goodbye:{c}"),
            (JobKind::Initiative { user_id, .. }, _) => format!("initiative:{user_id}"),
            (_, _) => format!("other:{}", self.created_at.timestamp_millis()),
        }
    }

    fn effective_priority(&self, now: DateTime<Utc>) -> f32 {
        let waited_min = (now - self.created_at).num_seconds().max(0) as f32 / 60.0;
        let kind_bonus = match self.kind {
            JobKind::Goodbye { .. } => 10.0,
            JobKind::Reply => 0.0,
            JobKind::CheckBack { .. } => 0.5,
            JobKind::Initiative { .. } => -0.5,
        };
        self.priority + kind_bonus + (waited_min / 10.0).min(1.5)
    }
}

/// What [`Scheduler::push`] did with a job.
#[derive(Debug, Clone)]
pub enum Pushed {
    Added,
    /// Merged into the waiting job for the same chat or person, shown as
    /// it is now.
    Merged(Box<Job>),
    /// A check-back took the place of this waiting reply.
    Replaced(Box<Job>),
    /// A promised check-back waits for this chat; the job waits for it.
    WaitsForCheckBack(Box<Job>),
}

impl Job {
    /// `reply`, `initiative`, `goodbye` or `check_back`.
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            JobKind::Reply => "reply",
            JobKind::Initiative { .. } => "initiative",
            JobKind::Goodbye { .. } => "goodbye",
            JobKind::CheckBack { .. } => "check_back",
        }
    }

    /// The person an initiative or a check-back is for.
    pub fn user(&self) -> Option<UserId> {
        match &self.kind {
            JobKind::Initiative { user_id, .. } => Some(*user_id),
            JobKind::CheckBack { user_id, .. } => *user_id,
            _ => None,
        }
    }

    /// The job for the debug log.
    pub fn debug_json(&self, now: DateTime<Utc>) -> serde_json::Value {
        let reason = match &self.kind {
            JobKind::Initiative { reason, .. } => Some(reason.as_str().to_string()),
            JobKind::Goodbye { reason, back } => Some(format!("{reason}; back {back}")),
            JobKind::CheckBack { said_at, .. } => Some(format!("promised at {said_at}")),
            JobKind::Reply => None,
        };
        serde_json::json!({
            "kind": self.kind_name(),
            "reason": reason,
            "chat_id": self.chat_id,
            "platform": self.platform,
            "priority": self.priority,
            "effective_priority": self.effective_priority(now),
            "created_at": self.created_at,
            "not_before": self.not_before,
            "wait_seconds": (self.not_before - now).num_seconds().max(0),
            "on_presence": self.on_presence,
        })
    }
}

#[derive(Default)]
pub struct Scheduler {
    jobs: Mutex<HashMap<String, Job>>,
    notify: Notify,
    busy: std::sync::atomic::AtomicBool,
    /// The job taken last, until the worker reports it done.
    running: Mutex<Option<Job>>,
}

impl Scheduler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a job. A second reply job for the same chat is merged: the
    /// earliest start time and the highest priority win. A check-back
    /// replaces a waiting reply, and new messages wait for it.
    pub fn push(&self, job: Job) -> Pushed {
        let key = job.key();
        let mut out = Pushed::Added;
        if let Ok(mut jobs) = self.jobs.lock() {
            match jobs.get_mut(&key) {
                Some(existing) if matches!(job.kind, JobKind::CheckBack { .. }) => {
                    let priority = existing.priority.max(job.priority);
                    let before = existing.clone();
                    *existing = job;
                    existing.priority = priority;
                    out = Pushed::Replaced(Box::new(before));
                }
                Some(existing) if matches!(existing.kind, JobKind::CheckBack { .. }) => {
                    existing.priority = existing.priority.max(job.priority);
                    out = Pushed::WaitsForCheckBack(Box::new(existing.clone()));
                }
                Some(existing) => {
                    existing.not_before = existing.not_before.min(job.not_before);
                    existing.priority = existing.priority.max(job.priority);
                    existing.on_presence |= job.on_presence;
                    if !matches!(job.kind, JobKind::Reply) {
                        existing.kind = job.kind;
                    }
                    out = Pushed::Merged(Box::new(existing.clone()));
                }
                None => {
                    jobs.insert(key, job);
                }
            }
        }
        self.notify.notify_one();
        out
    }

    pub fn wake(&self) {
        self.notify.notify_one();
    }

    pub async fn notified(&self) {
        self.notify.notified().await
    }

    /// Removes and returns the best ready job.
    pub fn take_ready(
        &self,
        now: DateTime<Utc>,
        online: &dyn Fn(&Platform) -> bool,
    ) -> Option<Job> {
        let mut jobs = self.jobs.lock().ok()?;
        let best = jobs
            .iter()
            .filter(|(_, j)| {
                j.not_before <= now || (j.on_presence && j.platform.as_ref().is_some_and(online))
            })
            .max_by(|a, b| {
                a.1.effective_priority(now)
                    .total_cmp(&b.1.effective_priority(now))
            })
            .map(|(k, _)| k.clone())?;
        let job = jobs.remove(&best);
        if let Ok(mut r) = self.running.lock() {
            r.clone_from(&job);
        }
        job
    }

    /// The job running now, if any.
    pub fn running(&self) -> Option<Job> {
        self.running.lock().ok().and_then(|r| r.clone())
    }

    /// When the next job becomes ready on time alone.
    pub fn next_due(&self) -> Option<DateTime<Utc>> {
        self.jobs.lock().ok()?.values().map(|j| j.not_before).min()
    }

    pub fn pending(&self) -> Vec<Job> {
        self.jobs
            .lock()
            .map(|j| j.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Whether a reply or goodbye waits for `chat`. A check-back does not
    /// count: it can be hours away and opens the chat again itself.
    pub fn has_job_for(&self, chat: &ChatId) -> bool {
        self.jobs
            .lock()
            .map(|j| {
                j.values().any(|x| {
                    x.chat_id.as_ref() == Some(chat) && !matches!(x.kind, JobKind::CheckBack { .. })
                })
            })
            .unwrap_or(false)
    }

    /// Drops waiting jobs for `chats`, and with `user` the conversations
    /// she meant to start with them. Returns how many were dropped.
    pub fn drop_for(&self, chats: &[ChatId], user: Option<&UserId>) -> usize {
        let Ok(mut jobs) = self.jobs.lock() else {
            return 0;
        };
        let before = jobs.len();
        jobs.retain(|_, j| {
            let chat = j.chat_id.as_ref().is_some_and(|c| chats.contains(c));
            let person = match &j.kind {
                JobKind::Initiative { user_id, .. } => Some(user_id) == user,
                _ => false,
            };
            !chat && !person
        });
        before - jobs.len()
    }

    /// Moves check-backs on `platform` to `at` at the latest: she is at the
    /// phone now, so the people she promised to write back come first.
    pub fn bring_forward_check_backs(&self, platform: &Platform, at: DateTime<Utc>) {
        let mut moved = false;
        if let Ok(mut jobs) = self.jobs.lock() {
            for j in jobs.values_mut() {
                if matches!(j.kind, JobKind::CheckBack { .. })
                    && j.platform.as_ref() == Some(platform)
                    && j.not_before > at
                {
                    j.not_before = at;
                    moved = true;
                }
            }
        }
        if moved {
            self.notify.notify_one();
        }
    }

    pub fn set_busy(&self, busy: bool) {
        self.busy.store(busy, std::sync::atomic::Ordering::SeqCst);
        if !busy && let Ok(mut r) = self.running.lock() {
            *r = None;
        }
    }

    /// Whether a turn is running right now.
    pub fn is_busy(&self) -> bool {
        self.busy.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn has_ready(&self, now: DateTime<Utc>) -> bool {
        self.jobs
            .lock()
            .map(|j| j.values().any(|x| x.not_before <= now))
            .unwrap_or(false)
    }

    /// Like [`Self::has_ready`], also counting jobs released by presence.
    pub fn has_startable(&self, now: DateTime<Utc>, online: &dyn Fn(&Platform) -> bool) -> bool {
        self.jobs
            .lock()
            .map(|j| {
                j.values().any(|x| {
                    x.not_before <= now
                        || (x.on_presence && x.platform.as_ref().is_some_and(online))
                })
            })
            .unwrap_or(false)
    }
}
