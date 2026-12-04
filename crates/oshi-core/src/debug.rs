//! Debug mode: structured entries about what the engine does, for the
//! owner (`logging.debug`, off by default).
//!
//! Code that has something to say asks [`DebugLog::when_on`] first, so
//! nothing is built or cloned while debug mode is off. Entries go into a
//! bounded channel and a writer stores them off the hot path; a full
//! channel drops the entry and counts it instead of slowing a reply.
//!
//! Every entry about a person or a chat carries their ids, so a later
//! per-person delete can find it. Work that runs for one chat (a turn, a
//! background job) sets a [`DebugScope`]; entries made inside it without
//! ids of their own take the scope's.

use std::cell::RefCell;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{ChatId, UserId};
use crate::time::SharedClock;

/// Entry kinds are `<group>.<what>`; filters match the group or the whole kind.
pub mod kind {
    /// A request to a model with its prompt and answer.
    pub const LLM: &str = "llm.request";
    /// A provider call that is tried again after a network error or 429/5xx.
    pub const LLM_RETRY: &str = "llm.retry";
    /// A speech-to-text request.
    pub const TRANSCRIBE: &str = "llm.transcribe";
    /// One tool call with its arguments and result.
    pub const TOOL: &str = "tool.call";
    pub const QUEUED: &str = "scheduler.queued";
    pub const MERGED: &str = "scheduler.merged";
    pub const STARTED: &str = "scheduler.started";
    pub const FINISHED: &str = "scheduler.finished";
    pub const INCIDENT: &str = "watcher.incident";
    pub const RECOVERY: &str = "watcher.recovery";
    pub const PICK_UP: &str = "life.pick_up";
    pub const WINDOW: &str = "life.window";
    pub const INITIATIVE: &str = "life.initiative";
    pub const PRESENCE: &str = "life.presence";
    pub const BLOCK: &str = "life.block";
    pub const DAY: &str = "life.day";
    pub const ACTIVITY: &str = "life.activity";
    pub const EVENT_ROLL: &str = "life.event_roll";
    pub const EVENT_PLAN: &str = "life.event_plan";
    pub const USER_PRESENCE: &str = "people.presence";
    pub const CONTACTS: &str = "people.contacts";
    pub const TRAVEL: &str = "travel.lookup";
    pub const TOUCH: &str = "avatar.touch";
    pub const JOB: &str = "background.job";
    pub const INBOUND: &str = "message.inbound";
    pub const DEBUG: &str = "debug.state";

    /// The groups in the order the settings UI shows them.
    pub const GROUPS: &[&str] = &[
        "llm",
        "tool",
        "scheduler",
        "life",
        "watcher",
        "background",
        "people",
        "travel",
        "avatar",
        "message",
        "debug",
    ];
}

/// One thing the engine did, as stored in the debug log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DebugEntry {
    /// Set by the store; 0 before.
    #[serde(default)]
    pub id: i64,
    pub at: DateTime<Utc>,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<UserId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// One line for lists.
    pub summary: String,
    #[serde(default)]
    pub body: Value,
}

impl DebugEntry {
    /// The group of the kind: `llm` for `llm.request`.
    pub fn group(&self) -> &str {
        self.kind.split('.').next().unwrap_or(&self.kind)
    }
}

/// Who and what the running work is about.
#[derive(Debug, Clone, Default)]
pub struct DebugScope {
    pub user_id: Option<UserId>,
    pub chat_id: Option<ChatId>,
    /// What runs: `reply`, `background: appraise`, ...
    pub job: Option<String>,
    /// The log, so code without a handle (a provider retrying) can write.
    pub log: Option<DebugLog>,
}

tokio::task_local! {
    static SCOPE: RefCell<DebugScope>;
}

/// Runs `f` with `scope` as the current debug scope.
pub async fn scoped<F: Future>(scope: DebugScope, f: F) -> F::Output {
    SCOPE.scope(RefCell::new(scope), f).await
}

/// The current scope, or an empty one outside [`scoped`].
pub fn scope() -> DebugScope {
    SCOPE.try_with(|s| s.borrow().clone()).unwrap_or_default()
}

/// Sets who and which chat the running work is about once it is known (a
/// turn learns its user after loading the chat). `None` keeps what is set.
pub fn set_scope_ids(user: Option<UserId>, chat: Option<ChatId>) {
    let _ = SCOPE.try_with(|s| {
        let mut s = s.borrow_mut();
        if user.is_some() {
            s.user_id = user;
        }
        if chat.is_some() {
            s.chat_id = chat;
        }
    });
}

/// The log of the current scope when debug mode is on.
pub fn here() -> Option<DebugLog> {
    SCOPE
        .try_with(|s| s.borrow().log.clone())
        .ok()
        .flatten()
        .filter(DebugLog::is_on)
}

struct Inner {
    on: AtomicBool,
    connected: AtomicBool,
    sink: Mutex<Option<SyncSender<DebugEntry>>>,
    dropped: AtomicU64,
    clock: SharedClock,
}

/// Handle to the debug log. Cheap to clone; every clone writes to the
/// same place.
#[derive(Clone)]
pub struct DebugLog(Arc<Inner>);

impl std::fmt::Debug for DebugLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DebugLog")
            .field("on", &self.is_on())
            .field("dropped", &self.dropped())
            .finish()
    }
}

impl DebugLog {
    /// A log that is off and writes nowhere until [`Self::connect`].
    pub fn new(clock: SharedClock) -> Self {
        Self(Arc::new(Inner {
            on: AtomicBool::new(false),
            connected: AtomicBool::new(false),
            sink: Mutex::new(None),
            dropped: AtomicU64::new(0),
            clock,
        }))
    }

    /// Where entries go. Without a sink nothing is collected.
    pub fn connect(&self, tx: SyncSender<DebugEntry>) {
        if let Ok(mut s) = self.0.sink.lock() {
            *s = Some(tx);
            self.0.connected.store(true, Ordering::SeqCst);
        }
    }

    pub fn set_on(&self, on: bool) {
        self.0.on.store(on, Ordering::SeqCst);
    }

    /// Debug mode is on and there is somewhere to write.
    pub fn is_on(&self) -> bool {
        self.0.on.load(Ordering::Relaxed) && self.0.connected.load(Ordering::Relaxed)
    }

    /// `Some(self)` while debug mode is on, for `if let` at call sites.
    pub fn when_on(&self) -> Option<&Self> {
        self.is_on().then_some(self)
    }

    /// Entries lost because the writer could not keep up.
    pub fn dropped(&self) -> u64 {
        self.0.dropped.load(Ordering::Relaxed)
    }

    pub fn now(&self) -> DateTime<Utc> {
        self.0.clock.now()
    }

    /// Adds an entry. Without ids of its own it takes the current scope's.
    pub fn record(
        &self,
        kind: &str,
        user_id: Option<UserId>,
        chat_id: Option<ChatId>,
        summary: impl Into<String>,
        body: Value,
    ) {
        if !self.is_on() {
            return;
        }
        let (user_id, chat_id) = if user_id.is_none() && chat_id.is_none() {
            let s = scope();
            (s.user_id, s.chat_id)
        } else {
            (user_id, chat_id)
        };
        self.send(DebugEntry {
            id: 0,
            at: self.now(),
            kind: kind.to_string(),
            user_id,
            chat_id,
            summary: crate::text::truncate_chars(&summary.into(), 300),
            body,
        });
    }

    fn send(&self, entry: DebugEntry) {
        let Ok(sink) = self.0.sink.lock() else {
            return;
        };
        let Some(tx) = sink.as_ref() else {
            return;
        };
        match tx.try_send(entry) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.0.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}
