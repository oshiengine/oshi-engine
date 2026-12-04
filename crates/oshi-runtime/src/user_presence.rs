//! Whether the people she talks with are around, per platform: online,
//! idle or offline, and when they were last active.
//!
//! Three sources, by platform:
//!
//! - browser clients (web chat, novel): the open event sockets of that
//!   user on that platform. A page is online while it is active, idle once
//!   it says so or `users.client_idle_minutes` pass without an `active`
//!   frame, and offline when its last socket has been closed for
//!   [`CLOSE_GRACE_SECS`], so a reload does not flap;
//! - modules for platforms with a presence API report it
//!   (`POST /v1/modules/self/presence`);
//! - everywhere else (Telegram's Bot API has none) a person counts as
//!   online for [`RECENT_MINUTES`] after they wrote, then as last seen.
//!
//! The state lives in memory and is saved in the settings table on every
//! change, so a restart keeps last seen times, and a page that reconnects
//! within a minute of the start does not count as arriving again.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Duration, Utc};
use oshi_core::Result;
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::ids::UserId;
use oshi_core::module::capability;
use oshi_core::platform::Platform;
use oshi_core::presence::{PlatformState, PresenceReport, PresenceShown, UserState};
use oshi_store::{chats, settings, users};
use serde::{Deserialize, Serialize};

use crate::Engine;
use crate::novel::is_novel;

const SAVED_KEY: &str = "users.presence";
/// A page whose last socket closed keeps its state this long.
pub const CLOSE_GRACE_SECS: i64 = 20;
/// After a start, pages that were open get this long to reconnect.
const START_GRACE_SECS: i64 = 60;
/// Without a presence API, someone counts as online this long after they wrote.
pub const RECENT_MINUTES: i64 = 5;

struct Conn {
    active: bool,
    last_active: DateTime<Utc>,
}

#[derive(Default)]
struct Track {
    conns: HashMap<u64, Conn>,
    /// A page was open here; its sockets decide.
    socket: bool,
    /// With no socket open, the last state holds until then.
    hold_until: Option<DateTime<Utc>>,
    /// What a module said, on platforms with a presence API.
    reported: Option<UserState>,
    last_active_at: Option<DateTime<Utc>>,
    /// Last state published.
    state: UserState,
    since: Option<DateTime<Utc>>,
}

impl Track {
    fn touch(&mut self, at: DateTime<Utc>) {
        if self.last_active_at.is_none_or(|t| t < at) {
            self.last_active_at = Some(at);
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    state: UserState,
    since: DateTime<Utc>,
    #[serde(default)]
    last_active_at: Option<DateTime<Utc>>,
    #[serde(default)]
    socket: bool,
}

#[derive(Default)]
pub(crate) struct PeopleState {
    tracks: Mutex<HashMap<(UserId, Platform), Track>>,
    next_conn: AtomicU64,
}

/// A state that changed, to publish.
struct Change {
    user: UserId,
    from: UserState,
    now: PlatformState,
}

struct Rules {
    now: DateTime<Utc>,
    idle_after: Duration,
}

impl Rules {
    fn state(&self, t: &Track) -> UserState {
        let now = self.now;
        if t.socket {
            if !t.conns.is_empty() {
                let active = t
                    .conns
                    .values()
                    .any(|c| c.active && now - c.last_active < self.idle_after);
                return if active {
                    UserState::Online
                } else {
                    UserState::Idle
                };
            }
            return match t.hold_until {
                Some(h) if now < h => t.state,
                _ => UserState::Offline,
            };
        }
        if let Some(r) = t.reported {
            return r;
        }
        match t.last_active_at {
            Some(a) if now - a < Duration::minutes(RECENT_MINUTES) => UserState::Online,
            _ => UserState::Offline,
        }
    }
}

impl Engine {
    fn presence_rules(&self) -> Rules {
        let minutes = self.config().users.client_idle_minutes.clamp(1, 1440);
        Rules {
            now: self.now(),
            idle_after: Duration::minutes(minutes as i64),
        }
    }

    /// What she can see of people on `platform`, like the real app shows a
    /// contact.
    pub fn presence_shown(&self, platform: &Platform) -> PresenceShown {
        match platform.as_str() {
            Platform::NOVEL
            | Platform::TERMINAL
            | Platform::EMAIL
            | Platform::PHONE
            | Platform::OPENAI_API => PresenceShown::Nothing,
            _ if self.is_client_platform(platform) => PresenceShown::Full,
            _ if self.platform_caps(platform).has(capability::PRESENCE) => PresenceShown::Full,
            _ => PresenceShown::LastSeen,
        }
    }

    /// Re-evaluates the tracks `pick` selects and returns what changed.
    fn evaluate(&self, pick: &dyn Fn(&UserId, &Platform) -> bool) -> Vec<Change> {
        let rules = self.presence_rules();
        let mut out = Vec::new();
        let Ok(mut tracks) = self.inner.people.tracks.lock() else {
            return out;
        };
        for ((uid, p), t) in tracks.iter_mut() {
            if !pick(uid, p) {
                continue;
            }
            let state = rules.state(t);
            if state == t.state && t.since.is_some() {
                continue;
            }
            let from = t.state;
            t.state = state;
            t.since = Some(rules.now);
            if state == UserState::Offline {
                t.hold_until = None;
            }
            out.push(Change {
                user: *uid,
                from,
                now: PlatformState {
                    platform: p.clone(),
                    state,
                    since: rules.now,
                    last_active_at: t.last_active_at,
                    shown: PresenceShown::Nothing,
                },
            });
        }
        out
    }

    /// Publishes changes to admins, saves them, and lets novel mode notice
    /// someone who opened the page while standing where she is.
    async fn publish_presence(&self, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        for c in &changes {
            let mut p = c.now.clone();
            p.shown = self.presence_shown(&p.platform);
            tracing::debug!(user = %c.user, platform = %p.platform, state = p.state.as_str(), "user presence");
            if let Some(d) = self.inner.debug.log.when_on() {
                let uid = c.user;
                let name = self
                    .inner
                    .db
                    .call(move |conn| oshi_store::users::get(conn, &uid))
                    .await
                    .ok()
                    .flatten()
                    .map(|u| u.display_name)
                    .unwrap_or_else(|| uid.to_string());
                d.record(
                    oshi_core::debug::kind::USER_PRESENCE,
                    Some(c.user),
                    None,
                    format!(
                        "{name} on {}: {} to {}",
                        p.platform,
                        c.from.as_str(),
                        p.state.as_str()
                    ),
                    serde_json::to_value(&p).unwrap_or_default(),
                );
            }
            self.inner.bus.publish(
                Audience::Admin,
                EngineEvent::UserPresence {
                    user_id: c.user,
                    presence: p,
                },
            );
        }
        self.save_presence().await;
        for c in changes {
            if is_novel(&c.now.platform)
                && c.from == UserState::Offline
                && c.now.state == UserState::Online
                && let Err(e) = self.novel_returned(c.user).await
            {
                tracing::warn!(error = %e, "noticing a novel arrival failed");
            }
        }
    }

    async fn settle(&self, user: UserId, platform: &Platform) {
        let p = platform.clone();
        let changes = self.evaluate(&|u, q| *u == user && *q == p);
        self.publish_presence(changes).await;
    }

    /// Re-evaluates everyone: idle timeouts, closed pages after the grace,
    /// the end of the minutes after a message. The life tick runs it.
    pub async fn refresh_presence(&self) {
        let changes = self.evaluate(&|_, _| true);
        self.publish_presence(changes).await;
    }

    /// A browser client of `user` opened its event socket on `platform`,
    /// in use or already idle. Returns the connection id, or `None` when no
    /// browser client serves that platform.
    pub async fn client_opened(
        &self,
        user: UserId,
        platform: &Platform,
        active: bool,
    ) -> Option<u64> {
        if !self.is_client_platform(platform) {
            return None;
        }
        let id = self.inner.people.next_conn.fetch_add(1, Ordering::Relaxed) + 1;
        let now = self.now();
        if let Ok(mut t) = self.inner.people.tracks.lock() {
            let t = t.entry((user, platform.clone())).or_default();
            t.conns.insert(
                id,
                Conn {
                    active,
                    last_active: now,
                },
            );
            t.socket = true;
            t.hold_until = None;
            if active {
                t.touch(now);
            }
        }
        self.settle(user, platform).await;
        Some(id)
    }

    /// The page says it is in use (`{"type":"active"}`) or went idle
    /// (`{"type":"idle"}`).
    pub async fn client_activity(
        &self,
        user: UserId,
        platform: &Platform,
        conn: u64,
        active: bool,
    ) {
        let now = self.now();
        if let Ok(mut t) = self.inner.people.tracks.lock()
            && let Some(t) = t.get_mut(&(user, platform.clone()))
            && let Some(c) = t.conns.get_mut(&conn)
        {
            c.active = active;
            if active {
                c.last_active = now;
                t.touch(now);
            }
        }
        self.settle(user, platform).await;
    }

    /// The socket closed. With no other socket open, the page keeps its
    /// state for [`CLOSE_GRACE_SECS`].
    pub async fn client_closed(&self, user: UserId, platform: &Platform, conn: u64) {
        let rules = self.presence_rules();
        let now = rules.now;
        let mut last = false;
        if let Ok(mut t) = self.inner.people.tracks.lock()
            && let Some(t) = t.get_mut(&(user, platform.clone()))
            && let Some(c) = t.conns.remove(&conn)
        {
            if c.active && now - c.last_active < rules.idle_after {
                t.touch(now);
            }
            if t.conns.is_empty() {
                t.hold_until = Some(now + Duration::seconds(CLOSE_GRACE_SECS));
                last = true;
            }
        }
        self.settle(user, platform).await;
        if last {
            let e = self.clone();
            let p = platform.clone();
            tokio::spawn(async move {
                let wait = std::time::Duration::from_secs(CLOSE_GRACE_SECS as u64 + 1);
                tokio::time::sleep(wait).await;
                e.settle(user, &p).await;
            });
        }
    }

    /// Someone wrote on `platform` at `at`. Open pages there count as in use.
    pub(crate) async fn note_activity(&self, user: UserId, platform: &Platform, at: DateTime<Utc>) {
        if let Ok(mut t) = self.inner.people.tracks.lock() {
            let t = t.entry((user, platform.clone())).or_default();
            t.touch(at);
            for c in t.conns.values_mut() {
                c.active = true;
                c.last_active = c.last_active.max(at);
            }
        }
        self.settle(user, platform).await;
    }

    /// A module says how an account on its platform is. Answers the user
    /// it belongs to, or `None` for an account nobody owns.
    pub async fn report_presence(
        &self,
        module_id: &str,
        r: PresenceReport,
    ) -> Result<Option<UserId>> {
        let serves = self
            .modules()
            .iter()
            .any(|m| m.hello.module_id == module_id && m.hello.platforms.contains(&r.platform));
        if !serves {
            return Err(oshi_core::Error::forbidden(format!(
                "module `{module_id}` does not serve `{}`; say hello with it first",
                r.platform
            )));
        }
        let (platform, ext) = (r.platform.clone(), r.external_id.trim().to_string());
        let Some(user) = self
            .inner
            .db
            .call(move |c| users::find_by_identity(c, &platform, &ext))
            .await?
        else {
            return Ok(None);
        };
        let now = self.now();
        if let Ok(mut t) = self.inner.people.tracks.lock() {
            let t = t.entry((user.id, r.platform.clone())).or_default();
            t.reported = Some(r.state);
            match r.last_active_at {
                Some(at) => t.touch(at.min(now)),
                None if r.state == UserState::Online => t.touch(now),
                None => {}
            }
        }
        self.settle(user.id, &r.platform).await;
        Ok(Some(user.id))
    }

    /// A module went away: what it reported about its platforms is stale.
    pub(crate) fn forget_reported(&self, platforms: &[Platform]) {
        if let Ok(mut t) = self.inner.people.tracks.lock() {
            for ((_, p), t) in t.iter_mut() {
                if platforms.contains(p) {
                    t.reported = None;
                }
            }
        }
    }

    /// The state of `user` on `platform` now.
    pub fn user_state(&self, user: UserId, platform: &Platform) -> UserState {
        let rules = self.presence_rules();
        self.inner
            .people
            .tracks
            .lock()
            .ok()
            .and_then(|t| t.get(&(user, platform.clone())).map(|t| rules.state(t)))
            .unwrap_or_default()
    }

    /// Where each person is around, by platform. `user` limits it to one.
    pub fn people_presence(&self, user: Option<UserId>) -> BTreeMap<UserId, Vec<PlatformState>> {
        let rules = self.presence_rules();
        let mut out: BTreeMap<UserId, Vec<PlatformState>> = BTreeMap::new();
        let rows: Vec<(UserId, PlatformState)> = {
            let Ok(t) = self.inner.people.tracks.lock() else {
                return out;
            };
            t.iter()
                .filter(|((u, _), _)| user.is_none_or(|x| x == *u))
                .map(|((u, p), t)| {
                    let state = rules.state(t);
                    let since = match t.since {
                        Some(s) if state == t.state => s,
                        _ => rules.now,
                    };
                    (
                        *u,
                        PlatformState {
                            platform: p.clone(),
                            state,
                            since,
                            last_active_at: t.last_active_at,
                            shown: PresenceShown::Nothing,
                        },
                    )
                })
                .collect()
        };
        for (u, mut p) in rows {
            p.shown = self.presence_shown(&p.platform);
            out.entry(u).or_default().push(p);
        }
        for list in out.values_mut() {
            list.sort_by(|a, b| a.platform.cmp(&b.platform));
        }
        out
    }

    /// What she sees of `user` when she picks up the phone in a chat on
    /// `platform`: online, away or last seen there, as that app shows it,
    /// and the other apps where they are online now.
    pub(crate) fn presence_lines(
        &self,
        user: &oshi_core::user::User,
        platform: &Platform,
        tz: chrono_tz::Tz,
    ) -> String {
        let now = self.now();
        let name = oshi_core::text::clean_name(&user.display_name);
        let list = self.presence_of(user.id);
        let mut lines = Vec::new();
        let here = list.iter().find(|p| &p.platform == platform);
        if let Some(p) = here {
            let app = p.platform.label();
            let line = match (p.shown, p.state) {
                (PresenceShown::Nothing, _) => None,
                (_, UserState::Online) | (PresenceShown::LastSeen, UserState::Idle) => {
                    Some(format!("{name} is online on {app} right now."))
                }
                (PresenceShown::Full, UserState::Idle) => Some(match p.last_active_at {
                    Some(a) => format!(
                        "{name} has {app} open but has been away from it for {}.",
                        crate::prompt::human_gap(now - a)
                    ),
                    None => format!("{name} has {app} open but is away from it."),
                }),
                (_, UserState::Offline) => p.last_active_at.map(|a| {
                    format!(
                        "{name} was last seen on {app} {}.",
                        crate::prompt::seen_at(a, now, tz)
                    )
                }),
            };
            lines.extend(line);
        }
        let elsewhere: Vec<String> = list
            .iter()
            .filter(|p| {
                &p.platform != platform
                    && p.shown != PresenceShown::Nothing
                    && p.state == UserState::Online
            })
            .map(|p| p.platform.label())
            .collect();
        if !elsewhere.is_empty() {
            lines.push(format!(
                "{name} is also online on {} right now.",
                elsewhere.join(" and ")
            ));
        }
        lines.join(" ")
    }

    /// Presence of one person on every platform she has seen them on.
    pub fn presence_of(&self, user: UserId) -> Vec<PlatformState> {
        self.people_presence(Some(user))
            .remove(&user)
            .unwrap_or_default()
    }

    /// A deleted person leaves no presence behind.
    pub(crate) async fn forget_presence(&self, user: UserId) {
        if let Ok(mut t) = self.inner.people.tracks.lock() {
            t.retain(|(u, _), _| *u != user);
        }
        self.save_presence().await;
    }

    pub(crate) async fn save_presence(&self) {
        let now = self.now();
        let saved: BTreeMap<String, Saved> = self
            .inner
            .people
            .tracks
            .lock()
            .map(|t| {
                t.iter()
                    .map(|((u, p), t)| {
                        (
                            format!("{u}/{p}"),
                            Saved {
                                state: t.state,
                                since: t.since.unwrap_or(now),
                                last_active_at: t.last_active_at,
                                socket: t.socket,
                            },
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Err(e) = self
            .inner
            .db
            .call(move |c| settings::set(c, SAVED_KEY, &saved, now))
            .await
        {
            tracing::warn!(error = %e, "could not save who is online");
        }
    }

    /// Puts saved presence back after a start. A page that was open keeps
    /// its state for [`START_GRACE_SECS`] while it reconnects. People the
    /// saved state does not know yet get their last message as last seen.
    pub(crate) async fn load_presence(&self) -> Result<()> {
        let now = self.now();
        let (saved, last) = self
            .inner
            .db
            .call(|c| {
                Ok((
                    settings::get::<BTreeMap<String, Saved>>(c, SAVED_KEY)?.unwrap_or_default(),
                    chats::last_user_messages(c)?,
                ))
            })
            .await?;
        let Ok(mut tracks) = self.inner.people.tracks.lock() else {
            return Ok(());
        };
        for (key, s) in saved {
            let Some((u, p)) = key.split_once('/') else {
                continue;
            };
            let Ok(u) = u.parse::<UserId>() else {
                continue;
            };
            let t = tracks.entry((u, Platform::new(p))).or_default();
            t.state = s.state;
            t.since = Some(s.since);
            t.last_active_at = s.last_active_at;
            t.socket = s.socket;
            if s.socket && s.state != UserState::Offline {
                t.hold_until = Some(now + Duration::seconds(START_GRACE_SECS));
            }
        }
        for (u, p, at) in last {
            let t = tracks.entry((u, p)).or_default();
            t.touch(at.min(now));
            if t.since.is_none() {
                t.since = Some(at.min(now));
            }
        }
        Ok(())
    }
}
