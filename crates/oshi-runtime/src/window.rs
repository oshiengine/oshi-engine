//! Availability windows. When she picks up the phone and answers, she
//! stays at it for a while: inside the window a new message on that
//! platform gets an answer with no reply delay. How long she stays comes
//! from `LifeSim::pick_up`. When she only has time to say she is busy, she
//! promises to write back, and a check-back job brings her back.
//!
//! Windows and promises live in the settings table, so a restart keeps
//! them.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::ids::{ChatId, UserId};
use oshi_core::platform::Platform;
use oshi_store::settings;
use serde::{Deserialize, Serialize};

use crate::scheduler::{Job, JobKind};
use crate::{Engine, PresenceTrack};

const WINDOWS_KEY: &str = "life.windows";
const CHECK_BACK_PREFIX: &str = "life.check_back.";

pub(crate) fn check_back_key(chat: &ChatId) -> String {
    format!("{CHECK_BACK_PREFIX}{chat}")
}

/// She is at the phone on one platform until `until`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Window {
    pub until: DateTime<Utc>,
    /// Why she puts the phone down then, for the goodbye.
    pub reason: String,
}

/// A promise to write back in a chat.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CheckBack {
    pub chat_id: ChatId,
    pub platform: Platform,
    pub user_id: Option<UserId>,
    pub at: DateTime<Utc>,
    /// When she said she was busy.
    pub said_at: DateTime<Utc>,
    /// The first message she put off.
    pub from: Option<DateTime<Utc>>,
    pub priority: f32,
}

impl CheckBack {
    fn job(&self) -> Job {
        Job {
            chat_id: Some(self.chat_id),
            platform: Some(self.platform.clone()),
            kind: JobKind::CheckBack {
                user_id: self.user_id,
                said_at: self.said_at,
                from: self.from,
            },
            priority: self.priority,
            created_at: self.said_at,
            not_before: self.at,
            on_presence: false,
        }
    }
}

impl Engine {
    /// The window open on `platform`, if it has not run out.
    pub(crate) fn window(&self, platform: &Platform) -> Option<Window> {
        let now = self.now();
        self.inner.presence.lock().ok().and_then(|m| {
            m.get(platform)
                .and_then(|t| t.window.clone())
                .filter(|w| w.until > now)
        })
    }

    /// Until when she is at the phone on `platform`, if a window is open.
    pub fn window_until(&self, platform: &Platform) -> Option<DateTime<Utc>> {
        self.window(platform).map(|w| w.until)
    }

    /// Opens a window, or keeps the longer one, and shows her online.
    pub(crate) async fn open_window(&self, platform: &Platform, w: Window) {
        let now = self.now();
        if let Ok(mut m) = self.inner.presence.lock() {
            let t = m.entry(platform.clone()).or_insert(PresenceTrack {
                online: false,
                until: now,
                leaving: false,
                away_until: None,
                window: None,
            });
            if t.window
                .as_ref()
                .is_none_or(|old| old.until <= now || old.until < w.until)
            {
                t.window = Some(w.clone());
            }
            t.away_until = None;
        }
        tracing::debug!(%platform, until = %w.until, "availability window opened");
        crate::turn::set_online(self, platform, true);
        // At the phone now: promised answers on this platform come first.
        self.inner
            .scheduler
            .bring_forward_check_backs(platform, now + chrono::Duration::seconds(2));
        self.save_windows().await;
    }

    /// Ends the window on `platform` early (she went offline or left).
    pub(crate) async fn close_window(&self, platform: &Platform) {
        let had = self
            .inner
            .presence
            .lock()
            .ok()
            .and_then(|mut m| m.get_mut(platform).and_then(|t| t.window.take()))
            .is_some();
        if had {
            self.save_windows().await;
        }
    }

    /// When she has to stop on `platform` and why: the end of the window,
    /// or of the online stretch her plan gives her.
    pub(crate) fn offline_at(&self, platform: &Platform) -> Option<(DateTime<Utc>, String)> {
        if let Some(w) = self.window(platform) {
            return Some((w.until, w.reason));
        }
        self.life()
            .next_offline(self.now(), platform.as_str(), &self.emotion())
    }

    pub(crate) async fn save_windows(&self) {
        let now = self.now();
        let open: std::collections::BTreeMap<String, Window> = self
            .inner
            .presence
            .lock()
            .map(|m| {
                m.iter()
                    .filter_map(|(p, t)| {
                        t.window
                            .clone()
                            .filter(|w| w.until > now)
                            .map(|w| (p.to_string(), w))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let r = self
            .inner
            .db
            .call(move |c| {
                if open.is_empty() {
                    settings::delete(c, WINDOWS_KEY)
                } else {
                    settings::set(c, WINDOWS_KEY, &open, now)
                }
            })
            .await;
        if let Err(e) = r {
            tracing::warn!(error = %e, "could not save availability windows");
        }
    }

    /// Queues a check-back and keeps it across restarts.
    pub(crate) async fn promise_check_back(&self, cb: CheckBack) -> Result<()> {
        let now = self.now();
        let key = check_back_key(&cb.chat_id);
        let row = cb.clone();
        self.inner
            .db
            .call(move |c| settings::set(c, &key, &row, now))
            .await?;
        tracing::info!(chat = %cb.chat_id, at = %cb.at, "she will write back later");
        self.queue(
            cb.job(),
            "she promised to write back",
            || serde_json::json!({ "at": cb.at, "said_at": cb.said_at, "from": cb.from }),
        );
        Ok(())
    }

    /// The promise for `chat` is kept (or no longer needed).
    pub(crate) async fn forget_check_back(&self, chat: ChatId) {
        let key = check_back_key(&chat);
        if let Err(e) = self.inner.db.call(move |c| settings::delete(c, &key)).await {
            tracing::warn!(error = %e, "could not clear a check-back");
        }
    }

    /// Puts saved windows and check-backs back after a start.
    pub(crate) async fn restore_phone(&self) -> Result<()> {
        let now = self.now();
        let (windows, promises) = self
            .inner
            .db
            .call(|c| {
                Ok((
                    settings::get::<std::collections::BTreeMap<String, Window>>(c, WINDOWS_KEY)?
                        .unwrap_or_default(),
                    settings::list_prefix(c, CHECK_BACK_PREFIX)?,
                ))
            })
            .await?;
        if let Ok(mut m) = self.inner.presence.lock() {
            for (p, w) in windows.into_iter().filter(|(_, w)| w.until > now) {
                m.insert(
                    Platform::new(p),
                    PresenceTrack {
                        online: true,
                        until: w.until,
                        leaving: false,
                        away_until: None,
                        window: Some(w),
                    },
                );
            }
        }
        for (_, v) in promises {
            match serde_json::from_value::<CheckBack>(v) {
                Ok(cb) => self.queue(
                    cb.job(),
                    "a promise kept across a restart",
                    || serde_json::json!({ "at": cb.at }),
                ),
                Err(e) => tracing::warn!(error = %e, "unreadable check-back dropped"),
            }
        }
        Ok(())
    }
}
