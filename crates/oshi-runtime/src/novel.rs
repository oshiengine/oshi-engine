//! Novel mode: a shared world made of scenes.
//!
//! She is in one scene at a time, or away from the world (at work when
//! there is no work scene, commuting, ...). Her day plan decides where:
//! each block puts her in the first scene whose `activities` match it
//! (`scenes.rs`). Two things change that for a while:
//!
//! - `go_to`: she goes somewhere with a user. She stays there until that
//!   conversation has been quiet for `memory.session_idle_minutes` or the
//!   block of her plan ends, whichever comes first.
//! - `leave_conversation` in a novel chat: after the goodbye grace she is
//!   away for 45 minutes.
//!
//! Each user is in one scene too, kept in the settings table. Users walk to
//! public scenes, and into her own places while she is there and awake.
//! She is present for a user when both are in the same scene. A user left
//! in a private scene after she went is moved to the first public scene.
//!
//! When her plan moves her while she talks with someone in person, she says
//! goodbye first and goes after `life.goodbye_grace_seconds`, at most ten
//! minutes later.
//!
//! Every change of what a user sees goes to that user as `scene_changed`.
//! When she and a user end up in the same place, unread messages from that
//! user get a reply, like when she comes online on a platform.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Duration, Timelike, Utc};
use oshi_core::character::TravelMeans;
use oshi_core::emotion::{Emotion, EmotionState};
use oshi_core::event::{Audience, EngineEvent, TripView};
use oshi_core::feature;
use oshi_core::ids::{ChatId, MediaId, UserId};
use oshi_core::message::Role;
use oshi_core::platform::{ChatKind, Platform};
use oshi_core::presence::UserState;
use oshi_core::tool::{ToolOwner, ToolSpec};
use oshi_core::user::{User, UserRole};
use oshi_core::{Error, Result};
use oshi_life::{Activity, InitiativeReason, Season};
use oshi_store::chats::{self, Chat};
use oshi_store::{settings, users};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::Engine;
use crate::scenes::{self, Scene, place_for};
use crate::scheduler::{Job, JobKind};
use crate::signing::FileKind;
use crate::travel::Trip;

const HER_KEY: &str = "novel.her";
const PLACE_PREFIX: &str = "novel.place.";
/// How long she stays away after leaving a conversation in person.
const AWAY_AFTER_LEAVING_MIN: i64 = 45;
/// She waits this long for goodbyes at most before she goes.
const MAX_GOODBYE_HOLD_MIN: i64 = 10;
/// An exchange this recent means a conversation is going on.
const TALKING_MIN: i64 = 5;
/// She notices someone who walked in this long after they did.
const GREET_DELAY_MS: i64 = 1500;
/// Speech and animations start this long after they are sent, so every
/// open client can start them together.
pub(crate) const START_DELAY_MS: i64 = 600;

pub(crate) fn is_novel(p: &Platform) -> bool {
    p.as_str() == Platform::NOVEL
}

fn place_key(u: &UserId) -> String {
    format!("{PLACE_PREFIX}{u}")
}

#[derive(Default)]
pub(crate) struct NovelState {
    pub her: Mutex<HerTrack>,
    /// Last view sent to each user, so only changes go out.
    pub views: Mutex<HashMap<UserId, SceneView>>,
    /// One sync at a time.
    pub sync: tokio::sync::Mutex<()>,
    /// Touches on her avatar she has not reacted to yet, per chat.
    pub touches: Mutex<HashMap<ChatId, Vec<String>>>,
    /// When a touch of each user last reached her.
    pub touched_at: Mutex<HashMap<UserId, DateTime<Utc>>>,
}

/// Where she is, and what holds her somewhere else than her plan.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct HerTrack {
    /// Scene she is in; `None` while away.
    pub current: Option<String>,
    pub together: Option<Together>,
    pub left: Option<Left>,
    /// Her plan moves her and goodbyes were asked for at this time.
    pub leaving_since: Option<DateTime<Utc>>,
    /// On the way to `current` with someone (`go_to`).
    #[serde(default)]
    pub trip: Option<Trip>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Together {
    pub scene: String,
    pub chat_id: ChatId,
    pub user_id: UserId,
    pub until: DateTime<Utc>,
    pub last_activity: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Left {
    pub from: DateTime<Utc>,
    pub until: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UserPlace {
    scene: String,
    since: DateTime<Utc>,
    /// On the way to `scene` until the trip arrives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trip: Option<Trip>,
}

/// What one user sees, for change detection.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SceneView {
    pub location: String,
    pub name: String,
    pub present: bool,
    pub night: bool,
    pub background: Option<MediaId>,
    pub her_location: Option<String>,
    pub asleep: bool,
    pub activity: String,
    /// The trip the user is on.
    pub trip: Option<Trip>,
}

/// Where she is and why.
#[derive(Debug, Clone, Serialize)]
pub struct HerPlace {
    /// Scene id; `None` while she is away from the shared world.
    pub scene_id: Option<String>,
    pub scene_name: Option<String>,
    /// `plan`, `together` (she went there with someone), `leaving` (she
    /// is saying goodbye before her plan moves her), `left` (she left a
    /// conversation), `away` (her plan has no scene now).
    pub reason: &'static str,
    /// What she is doing, e.g. "free time".
    pub activity: String,
    pub activity_kind: Activity,
    pub asleep: bool,
    /// When this can change next: the end of the plan block or of the walk together.
    pub until: DateTime<Utc>,
    /// On the way to `scene_id` with someone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trip: Option<TripView>,
}

/// A scene with signed URLs for its backgrounds.
#[derive(Debug, Clone, Serialize)]
pub struct SceneOut {
    #[serde(flatten)]
    pub scene: Scene,
    pub background_url: Option<String>,
    pub background_night_url: Option<String>,
}

/// A scene in the user's picker.
#[derive(Debug, Clone, Serialize)]
pub struct PickerScene {
    #[serde(flatten)]
    pub scene: SceneOut,
    /// The user is here.
    pub here: bool,
    /// She is here.
    pub her_here: bool,
    /// About how long it takes to get here, and how, when the scenes are
    /// at places apart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<oshi_travel::Mode>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MoodView {
    /// Strongest emotion, when one stands out.
    pub dominant: Option<Emotion>,
    pub level: f32,
    pub energy: f32,
    /// Pleasure, -1 to 1.
    pub valence: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct HerView {
    /// She is in the same scene as the user.
    pub present: bool,
    #[serde(flatten)]
    pub place: HerPlace,
    pub mood: MoodView,
}

/// `GET /v1/novel/state`: everything a novel client draws.
#[derive(Debug, Clone, Serialize)]
pub struct NovelView {
    pub server_now: DateTime<Utc>,
    pub user_id: UserId,
    pub chat_id: ChatId,
    /// Where the user is; `None` when no scene can take them.
    pub scene: Option<SceneOut>,
    pub night: bool,
    /// The background in use now: the night one at night, when set.
    pub background_url: Option<String>,
    pub her: HerView,
    /// Scenes the user can go to: the public ones and her place while she
    /// is there and awake.
    pub scenes: Vec<PickerScene>,
    /// The user is on the way to `scene` and not there yet.
    pub trip: Option<TripView>,
}

/// Night by local hour, with longer nights in winter.
pub fn is_night(t: DateTime<Utc>, tz: chrono_tz::Tz) -> bool {
    let local = t.with_timezone(&tz);
    let (dawn, dusk) = match oshi_life::season(local.date_naive(), tz.name()) {
        Season::Winter => (7, 17),
        Season::Spring => (6, 20),
        Season::Summer => (6, 21),
        Season::Autumn => (7, 18),
    };
    let h = local.hour();
    h < dawn || h >= dusk
}

impl Engine {
    // ---- scenes and places ------------------------------------------------

    /// Every scene, by `order`.
    pub fn scenes(&self) -> Vec<Scene> {
        scenes::list(&self.inner.paths)
    }

    pub fn scene(&self, id: &str) -> Option<Scene> {
        scenes::get(&self.inner.paths, id)
    }

    /// Night in her time zone, when scenes switch to their night background.
    pub fn night_now(&self) -> bool {
        is_night(self.now(), self.config().character.tz())
    }

    /// Where her plan and what happened put her at `now`, before goodbyes.
    fn target(
        &self,
        now: DateTime<Utc>,
        t: &HerTrack,
        scenes: &[Scene],
    ) -> (Option<String>, &'static str, DateTime<Utc>) {
        let block = self.life().block_at(now);
        if let Some(l) = &t.left
            && l.from <= now
            && now < l.until
        {
            return (None, "left", l.until);
        }
        if let Some(g) = &t.together
            && scenes.iter().any(|s| s.id == g.scene)
        {
            return (Some(g.scene.clone()), "together", g.until);
        }
        match place_for(scenes, &block) {
            Some(s) => (Some(s.id.clone()), "plan", block.end),
            None => (None, "away", block.end),
        }
    }

    fn her_track(&self) -> HerTrack {
        self.inner
            .novel
            .her
            .lock()
            .map(|t| t.clone())
            .unwrap_or_default()
    }

    /// Scene she is in now, `None` while she is away.
    pub fn her_scene(&self) -> Option<String> {
        self.her_track().current
    }

    pub(crate) fn her_asleep(&self, now: DateTime<Utc>) -> bool {
        self.life().block_at(now).activity == Activity::Sleep
    }

    /// Where she is and why.
    pub fn her_place(&self) -> HerPlace {
        let now = self.now();
        let scenes = self.scenes();
        let track = self.her_track();
        let block = self.life().block_at(now);
        let (target, why, until) = self.target(now, &track, &scenes);
        let reason = if track.current != target {
            "leaving"
        } else {
            why
        };
        let trip = track
            .trip
            .as_ref()
            .filter(|t| t.active(now))
            .map(|t| trip_view(t, &scenes));
        HerPlace {
            scene_name: track
                .current
                .as_ref()
                .and_then(|id| scenes.iter().find(|s| &s.id == id))
                .map(|s| s.name.clone()),
            scene_id: track.current,
            reason,
            activity: crate::doing_label(&block),
            activity_kind: block.activity,
            asleep: block.activity == Activity::Sleep,
            until,
            trip,
        }
    }

    fn save_her(&self) {
        let track = self.her_track();
        let now = self.now();
        let db = self.inner.db.clone();
        tokio::spawn(async move {
            if let Err(e) = db
                .call(move |c| settings::set(c, HER_KEY, &track, now))
                .await
            {
                tracing::warn!(error = %e, "could not save where she is");
            }
        });
    }

    /// Drops novel state tied to deleted chats or a deleted person and
    /// returns the settings keys to delete with them.
    pub(crate) fn forget_novel(&self, chats: &[ChatId], user: Option<UserId>) -> Vec<String> {
        let ended = self.inner.novel.her.lock().ok().is_some_and(|mut t| {
            let hit = t
                .together
                .as_ref()
                .is_some_and(|g| chats.contains(&g.chat_id) || Some(g.user_id) == user);
            if hit {
                t.together = None;
            }
            hit
        });
        if ended {
            self.save_her();
        }
        let Some(u) = user else {
            return Vec::new();
        };
        if let Ok(mut v) = self.inner.novel.views.lock() {
            v.remove(&u);
        }
        vec![place_key(&u)]
    }

    pub(crate) async fn load_her(&self) -> Result<()> {
        let saved: Option<HerTrack> = self.inner.db.call(|c| settings::get(c, HER_KEY)).await?;
        if let (Some(s), Ok(mut t)) = (saved, self.inner.novel.her.lock()) {
            *t = s;
        }
        Ok(())
    }

    async fn stored_user_place(&self, uid: UserId) -> Result<Option<UserPlace>> {
        self.inner
            .db
            .call(move |c| settings::get(c, &place_key(&uid)))
            .await
    }

    pub(crate) async fn stored_place(&self, uid: UserId) -> Result<Option<String>> {
        Ok(self.stored_user_place(uid).await?.map(|p| p.scene))
    }

    /// The trip a user is on now, if any.
    pub async fn user_trip(&self, uid: UserId) -> Result<Option<Trip>> {
        let now = self.now();
        Ok(self
            .stored_user_place(uid)
            .await?
            .and_then(|p| p.trip)
            .filter(|t| t.active(now)))
    }

    /// Her walk with someone, while it lasts.
    pub(crate) fn her_trip(&self, now: DateTime<Utc>) -> Option<Trip> {
        self.her_track().trip.filter(|t| t.active(now))
    }

    async fn set_place(&self, uid: UserId, scene: &str, trip: Option<Trip>) -> Result<()> {
        let p = UserPlace {
            scene: scene.to_string(),
            since: self.now(),
            trip,
        };
        let now = self.now();
        self.inner
            .db
            .call(move |c| settings::set(c, &place_key(&uid), &p, now))
            .await
    }

    /// The scene a user is in. A user without one, or in a private scene
    /// she has left, goes to the first public scene.
    async fn place_of(
        &self,
        uid: UserId,
        scenes: &[Scene],
        her: Option<&str>,
    ) -> Result<Option<String>> {
        let stored = self.stored_place(uid).await?;
        let ok = |id: &str| {
            scenes
                .iter()
                .any(|s| s.id == id && (s.public || her == Some(id)))
        };
        let chosen = match &stored {
            Some(s) if ok(s) => Some(s.clone()),
            _ => scenes.iter().find(|s| s.public).map(|s| s.id.clone()),
        };
        if let Some(c) = &chosen
            && stored.as_ref() != Some(c)
        {
            self.set_place(uid, c, None).await?;
        }
        Ok(chosen)
    }

    /// Whether she and the user are in the same scene, or on the same
    /// walk there.
    pub async fn colocated(&self, uid: UserId) -> Result<bool> {
        let Some(her) = self.her_scene() else {
            return Ok(false);
        };
        let scenes = self.scenes();
        if self.place_of(uid, &scenes, Some(&her)).await?.as_deref() != Some(her.as_str()) {
            return Ok(false);
        }
        let now = self.now();
        let mine = self.user_trip(uid).await?;
        Ok(meets(mine.as_ref(), self.her_trip(now).as_ref()))
    }

    /// The user's novel chat, one per user. Created on first use.
    pub async fn novel_chat(&self, uid: UserId) -> Result<Chat> {
        let now = self.now();
        let platform = Platform::new(Platform::NOVEL);
        self.inner
            .db
            .call(move |c| {
                chats::get_or_create(
                    c,
                    &platform,
                    &uid.to_string(),
                    ChatKind::Private,
                    None,
                    Some(uid),
                    now,
                )
            })
            .await
    }

    /// Users with a novel chat, with that chat.
    async fn novel_users(&self) -> Result<Vec<(UserId, ChatId)>> {
        self.inner
            .db
            .call(|c| {
                Ok(chats::list(c)?
                    .into_iter()
                    .filter(|ch| is_novel(&ch.platform) && ch.kind == ChatKind::Private)
                    .filter_map(|ch| ch.user_id.map(|u| (u, ch.id)))
                    .collect())
            })
            .await
    }

    async fn require_novel_user(&self, uid: UserId) -> Result<User> {
        let u = self
            .inner
            .db
            .call(move |c| users::get(c, &uid))
            .await?
            .ok_or_else(|| Error::not_found(format!("user {uid}")))?;
        if !u.enabled || !self.feature_enabled(&u, feature::NOVEL) {
            return Err(Error::forbidden("novel mode is off for this user"));
        }
        Ok(u)
    }

    // ---- sync -------------------------------------------------------------

    /// Moves her where her plan says (after goodbyes to the people she is
    /// talking to) and sends every user what changed for them. The life
    /// tick runs it; so do moves and scene edits.
    pub async fn novel_sync(&self) -> Result<()> {
        self.sync_with(None, "sync").await
    }

    pub(crate) async fn sync_with(
        &self,
        acting: Option<(UserId, &'static str)>,
        fallback: &'static str,
    ) -> Result<()> {
        let _one = self.inner.novel.sync.lock().await;
        let now = self.now();
        let scenes = self.scenes();
        let idle = Duration::minutes(self.config().memory.session_idle_minutes.max(1) as i64);
        let (target, current, leaving_since) = {
            let mut t = self
                .inner
                .novel
                .her
                .lock()
                .map_err(|_| Error::internal("novel lock poisoned"))?;
            if t.left.as_ref().is_some_and(|l| now >= l.until) {
                t.left = None;
            }
            if t.trip.as_ref().is_some_and(|tr| !tr.active(now)) {
                t.trip = None;
            }
            if t.together.as_ref().is_some_and(|g| {
                now >= g.until
                    || now - g.last_activity >= idle
                    || !scenes.iter().any(|s| s.id == g.scene)
            }) {
                t.together = None;
            }
            let (target, _, _) = self.target(now, &t, &scenes);
            (target, t.current.clone(), t.leaving_since)
        };
        // A deleted scene cannot hold her.
        let current = current.filter(|c| scenes.iter().any(|s| &s.id == c));
        if target != current {
            let hold = match &current {
                Some(c) => self.goodbye_hold(c, now, leaving_since, &scenes).await?,
                None => false,
            };
            if !hold {
                self.commit_move(target.clone());
            }
        } else if leaving_since.is_some() {
            if let Ok(mut t) = self.inner.novel.her.lock() {
                t.leaving_since = None;
            }
            self.save_her();
        }
        self.publish_views(now, &scenes, acting, fallback).await
    }

    fn commit_move(&self, to: Option<String>) {
        let changed = self
            .inner
            .novel
            .her
            .lock()
            .map(|mut t| {
                let changed = t.current != to;
                t.current = to.clone();
                t.leaving_since = None;
                if changed {
                    t.trip = None;
                }
                changed
            })
            .unwrap_or(false);
        self.save_her();
        if !changed {
            return;
        }
        if let Ok(mut s) = self.inner.sessions.lock() {
            for s in s.values_mut().filter(|s| is_novel(&s.chat.platform)) {
                s.goodbye = None;
            }
        }
        let now = self.now();
        let block = self.life().block_at(now);
        let platform = Platform::new(Platform::NOVEL);
        self.inner.bus.publish(
            Audience::Platform(platform.clone()),
            EngineEvent::Presence {
                platform,
                online: to.is_some(),
                until: Some(block.end),
                activity: Some(crate::doing_label(&block)),
            },
        );
    }

    /// True while she should stay to say goodbye before leaving `cur`.
    async fn goodbye_hold(
        &self,
        cur: &str,
        now: DateTime<Utc>,
        leaving_since: Option<DateTime<Utc>>,
        scenes: &[Scene],
    ) -> Result<bool> {
        let places: HashMap<String, String> = self
            .inner
            .db
            .call(|c| settings::list_prefix(c, PLACE_PREFIX))
            .await?
            .into_iter()
            .filter_map(|(k, v)| {
                let p: UserPlace = serde_json::from_value(v).ok()?;
                Some((k.trim_start_matches(PLACE_PREFIX).to_string(), p.scene))
            })
            .collect();
        let talking: Vec<(ChatId, Option<DateTime<Utc>>)> = self
            .inner
            .sessions
            .lock()
            .map(|s| {
                s.values()
                    .filter(|s| {
                        is_novel(&s.chat.platform)
                            && now - s.last_activity < Duration::minutes(TALKING_MIN)
                            && s.chat.user_id.is_some_and(|u| {
                                places.get(&u.to_string()).map(String::as_str) == Some(cur)
                            })
                    })
                    .map(|s| (s.chat.id, s.goodbye.as_ref().map(|g| g.offline_at)))
                    .collect()
            })
            .unwrap_or_default();
        if talking.is_empty() || talking.iter().all(|(_, g)| g.is_some_and(|off| off <= now)) {
            return Ok(false);
        }
        if leaving_since.is_some_and(|t| now - t >= Duration::minutes(MAX_GOODBYE_HOLD_MIN)) {
            return Ok(false);
        }
        if leaving_since.is_none() {
            let life = self.life();
            let reason = life.leave_reason(&life.block_at(now));
            let back = self.back_text(cur, now, scenes);
            for (chat_id, said) in &talking {
                if said.is_none() {
                    let job = Job {
                        chat_id: Some(*chat_id),
                        platform: Some(Platform::new(Platform::NOVEL)),
                        kind: JobKind::Goodbye {
                            reason: reason.clone(),
                            back: back.clone(),
                        },
                        priority: 10.0,
                        created_at: now,
                        not_before: now,
                        on_presence: false,
                    };
                    self.queue(
                        job,
                        "she leaves the scene and says goodbye",
                        || serde_json::json!({ "scene": cur, "reason": reason, "back": back }),
                    );
                }
            }
            if let Ok(mut t) = self.inner.novel.her.lock() {
                t.leaving_since = Some(now);
            }
            self.save_her();
        }
        Ok(true)
    }

    /// When her plan brings her back to `scene`, e.g. "tomorrow around 08:00".
    fn back_text(&self, scene: &str, now: DateTime<Utc>, scenes: &[Scene]) -> String {
        let life = self.life();
        let tz = self.config().character.tz();
        let today = now.with_timezone(&tz).date_naive();
        let mut t = life.block_at(now).end;
        for _ in 0..48 {
            let b = life.block_at(t);
            if place_for(scenes, &b).is_some_and(|s| s.id == scene) {
                let local = b.start.with_timezone(&tz);
                let day = if local.date_naive() == today {
                    "today"
                } else {
                    "tomorrow"
                };
                return format!("{day} around {}", local.format("%H:%M"));
            }
            if b.end <= t || b.end - now > Duration::hours(36) {
                break;
            }
            t = b.end;
        }
        "another day".into()
    }

    /// When her plan moves her out of her scene within the next 45 minutes.
    pub(crate) fn leaving_soon(&self, now: DateTime<Utc>) -> Option<(DateTime<Utc>, String)> {
        let cur = self.her_scene()?;
        let scenes = self.scenes();
        let life = self.life();
        let mut t = now;
        for _ in 0..8 {
            let b = life.block_at(t);
            if b.start - now > Duration::minutes(45) {
                return None;
            }
            if b.start > now && place_for(&scenes, &b).map(|s| s.id.as_str()) != Some(&cur) {
                return Some((b.start, life.leave_reason(&b)));
            }
            if b.end <= t {
                return None;
            }
            t = b.end;
        }
        None
    }

    async fn publish_views(
        &self,
        now: DateTime<Utc>,
        scenes: &[Scene],
        acting: Option<(UserId, &'static str)>,
        fallback: &'static str,
    ) -> Result<()> {
        let her = self.her_scene();
        let her_trip = self.her_trip(now);
        let block = self.life().block_at(now);
        let asleep = block.activity == Activity::Sleep;
        let night = is_night(now, self.config().character.tz());
        for (uid, chat_id) in self.novel_users().await? {
            let Some(loc) = self.place_of(uid, scenes, her.as_deref()).await? else {
                continue;
            };
            let Some(scene) = scenes.iter().find(|s| s.id == loc) else {
                continue;
            };
            let trip = self.user_trip(uid).await?;
            let view = SceneView {
                location: loc.clone(),
                name: scene.name.clone(),
                present: her.as_deref() == Some(loc.as_str())
                    && meets(trip.as_ref(), her_trip.as_ref()),
                night,
                background: scene.background_for(night),
                her_location: her.clone(),
                asleep,
                activity: crate::doing_label(&block),
                trip,
            };
            let old = self
                .inner
                .novel
                .views
                .lock()
                .ok()
                .and_then(|v| v.get(&uid).cloned());
            if old.as_ref() == Some(&view) {
                continue;
            }
            let reason = match (&acting, &old) {
                (Some((a, r)), _) if *a == uid => *r,
                (_, None) => fallback,
                _ if fallback == "scene_edited" => fallback,
                (_, Some(o)) if o.trip.is_some() && view.trip.is_none() => "arrived",
                (_, Some(o))
                    if o.location != view.location
                        || o.her_location != view.her_location
                        || o.present != view.present =>
                {
                    "she_moved"
                }
                // Night, sleep or the next block of her day.
                _ => "time",
            };
            let background_url = match view.background {
                Some(m) => Some(self.background_url(m).await?),
                None => None,
            };
            self.inner.bus.publish(
                Audience::User(uid),
                EngineEvent::SceneChanged {
                    chat_id,
                    location: loc.clone(),
                    background: view.background.map(|m| m.to_string()),
                    character_present: view.present,
                    scene_name: Some(view.name.clone()),
                    background_url,
                    night,
                    her_location: her.clone(),
                    activity: Some(view.activity.clone()),
                    asleep,
                    reason: Some(reason.to_string()),
                    trip: view.trip.as_ref().map(|t| trip_view(t, scenes)),
                },
            );
            // She can hear the user now and could not before: she met them or woke up.
            let hears = |v: &SceneView| v.present && !v.asleep;
            let arrived = hears(&view) && !old.as_ref().is_some_and(hears);
            if let Ok(mut v) = self.inner.novel.views.lock() {
                v.insert(uid, view);
            }
            if arrived {
                // With the page open she sees them; after a restart the
                // first view is not an arrival.
                let open =
                    self.user_state(uid, &Platform::new(Platform::NOVEL)) == UserState::Online;
                if old.is_some() && open {
                    self.novel_noticed(uid, chat_id).await?;
                } else {
                    self.notice_unread(chat_id, uid).await?;
                }
            }
        }
        Ok(())
    }

    /// She meets a user: what they said while she was away gets a reply.
    /// Returns whether a reply was queued or already waits.
    async fn notice_unread(&self, chat_id: ChatId, uid: UserId) -> Result<bool> {
        if self.inner.scheduler.has_job_for(&chat_id) {
            return Ok(true);
        }
        let recent = self
            .inner
            .db
            .call(move |c| chats::recent(c, &chat_id, 20))
            .await?;
        if let Some(last) = recent.iter().rev().find(|m| m.is_memorable())
            && last.role == Role::User
        {
            self.schedule_reply(chat_id, uid, &Platform::new(Platform::NOVEL), last.id)
                .await?;
            return Ok(true);
        }
        Ok(false)
    }

    /// The user stands in front of her: in her scene with the novel page
    /// open and active, while she is awake.
    pub async fn in_front(&self, uid: UserId) -> bool {
        self.her_scene().is_some()
            && !self.her_asleep(self.now())
            && self.user_state(uid, &Platform::new(Platform::NOVEL)) == UserState::Online
            && self.colocated(uid).await.unwrap_or(false)
    }

    /// Names of the other users standing in front of her.
    pub(crate) async fn others_here(&self, uid: UserId) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for (other, _) in self.novel_users().await? {
            if other == uid || !self.in_front(other).await {
                continue;
            }
            if let Some(u) = self.inner.db.call(move |c| users::get(c, &other)).await? {
                out.push(oshi_core::text::clean_name(&u.display_name));
            }
        }
        Ok(out)
    }

    /// The novel page of `uid` opened again after it was closed.
    pub(crate) async fn novel_returned(&self, uid: UserId) -> Result<()> {
        if !self.in_front(uid).await {
            return Ok(());
        }
        let chat = self.novel_chat(uid).await?;
        self.novel_noticed(uid, chat.id).await
    }

    /// She sees a user who just came to stand in front of her: what she
    /// knew of where they went is over, what they said before gets an
    /// answer, and otherwise she may greet them.
    async fn novel_noticed(&self, uid: UserId, chat_id: ChatId) -> Result<()> {
        self.clear_whereabouts(uid).await;
        if self.notice_unread(chat_id, uid).await? {
            return Ok(());
        }
        self.maybe_greet(uid).await
    }

    /// Queues a greeting for someone who walked in without a word, within
    /// the limits of writing first (`LifeSim::may_greet`), while she is
    /// awake and not talking with someone else here.
    async fn maybe_greet(&self, uid: UserId) -> Result<()> {
        let now = self.now();
        if !self.config().life.initiative || self.her_asleep(now) {
            return Ok(());
        }
        let Some(u) = self.inner.db.call(move |c| users::get(c, &uid)).await? else {
            return Ok(());
        };
        if !u.enabled
            || u.role == UserRole::Guest
            || !self.feature_enabled(&u, feature::INITIATIVE)
            || !self.feature_enabled(&u, feature::NOVEL)
        {
            return Ok(());
        }
        let queued = self
            .inner
            .scheduler
            .pending()
            .into_iter()
            .any(|j| match j.kind {
                JobKind::Initiative { user_id, .. } => user_id == uid,
                JobKind::CheckBack { user_id, .. } => user_id == Some(uid),
                _ => false,
            });
        let talking = self
            .inner
            .sessions
            .lock()
            .map(|s| {
                s.values().any(|s| {
                    is_novel(&s.chat.platform)
                        && s.chat.user_id.is_some_and(|o| o != uid)
                        && now - s.last_activity < Duration::minutes(TALKING_MIN)
                })
            })
            .unwrap_or(false);
        if queued || talking {
            return Ok(());
        }
        let today = crate::life::her_day(self, now);
        let Some(ctx) =
            crate::life::initiative_context(self, &u, now, &today, Duration::zero(), 0.0).await?
        else {
            return Ok(());
        };
        if !self.life().may_greet(&ctx) {
            tracing::debug!(user = %u.display_name, "she noticed them come in; no greeting now");
            return Ok(());
        }
        tracing::info!(user = %u.display_name, "she noticed them come in");
        let job = Job {
            chat_id: None,
            platform: Some(Platform::new(Platform::NOVEL)),
            kind: JobKind::Initiative {
                user_id: uid,
                reason: InitiativeReason::WalkedIn,
            },
            priority: ctx.relationship.preference() + 1.0,
            created_at: now,
            not_before: now + Duration::milliseconds(GREET_DELAY_MS),
            on_presence: false,
        };
        self.queue(
            job,
            "they walked in where she is",
            || serde_json::json!({ "relationship": ctx.relationship }),
        );
        Ok(())
    }

    async fn background_url(&self, media: MediaId) -> Result<String> {
        let (token, _) = self
            .sign_file(FileKind::Background, &media.to_string())
            .await?;
        Ok(format!("/v1/novel/background/{token}"))
    }

    pub async fn scene_out(&self, scene: Scene) -> Result<SceneOut> {
        let background_url = match scene.background {
            Some(m) => Some(self.background_url(m).await?),
            None => None,
        };
        let background_night_url = match scene.background_night {
            Some(m) => Some(self.background_url(m).await?),
            None => None,
        };
        Ok(SceneOut {
            scene,
            background_url,
            background_night_url,
        })
    }

    // ---- what the API calls ----------------------------------------------

    /// What a novel client shows for one user.
    pub async fn novel_state(&self, uid: UserId) -> Result<NovelView> {
        self.require_novel_user(uid).await?;
        self.novel_chat(uid).await?;
        self.sync_with(None, "sync").await?;
        self.view_for(uid).await
    }

    async fn view_for(&self, uid: UserId) -> Result<NovelView> {
        let now = self.now();
        let chat = self.novel_chat(uid).await?;
        let scenes = self.scenes();
        let her = self.her_scene();
        let loc = self.place_of(uid, &scenes, her.as_deref()).await?;
        let night = is_night(now, self.config().character.tz());
        let asleep = self.her_asleep(now);
        let trip = self.user_trip(uid).await?;
        let her_trip = self.her_trip(now);
        let mut picker = Vec::new();
        let mut current = None;
        for s in &scenes {
            let her_here = her.as_deref() == Some(s.id.as_str());
            let here = loc.as_deref() == Some(s.id.as_str());
            if here {
                current = Some(self.scene_out(s.clone()).await?);
            }
            if s.public || (her_here && (!asleep || here)) {
                let far = match (&loc, here) {
                    (Some(l), false) => self.scene_distance(l, &s.id),
                    _ => None,
                };
                picker.push(PickerScene {
                    scene: self.scene_out(s.clone()).await?,
                    here,
                    her_here,
                    minutes: far.map(|f| f.1),
                    mode: far.map(|f| f.0),
                });
            }
        }
        let background_url = match current.as_ref().and_then(|c| c.scene.background_for(night)) {
            Some(m) => Some(self.background_url(m).await?),
            None => None,
        };
        let mood = self.emotion();
        let (dominant, level) = mood
            .dominant()
            .map(|(e, v)| (Some(e), v))
            .unwrap_or((None, 0.0));
        let present = her.is_some() && her == loc && meets(trip.as_ref(), her_trip.as_ref());
        Ok(NovelView {
            server_now: now,
            user_id: uid,
            chat_id: chat.id,
            scene: current,
            night,
            background_url,
            her: HerView {
                present,
                place: self.her_place(),
                mood: MoodView {
                    dominant,
                    level,
                    energy: mood.energy,
                    valence: mood.valence(),
                },
            },
            scenes: picker,
            trip: trip.as_ref().map(|t| trip_view(t, &scenes)),
        })
    }

    /// The user walks to `scene`: a public one, or hers while she is there
    /// and awake.
    pub async fn novel_move(&self, uid: UserId, scene: &str) -> Result<NovelView> {
        self.require_novel_user(uid).await?;
        let target = self
            .scene(scene)
            .ok_or_else(|| Error::not_found(format!("scene {scene}")))?;
        let her = self.her_scene();
        let with_her = her.as_deref() == Some(target.id.as_str());
        if !target.public && !(with_her && !self.her_asleep(self.now())) {
            return Err(Error::forbidden(
                "that scene is private: it can be visited only while she is there and awake",
            ));
        }
        self.novel_chat(uid).await?;
        // Walking away in front of her: she sees them go.
        if let Some(from) = her.as_deref().and_then(|h| self.scene(h))
            && from.id != target.id
            && self.in_front(uid).await
        {
            self.note_seen(uid, &from, &target).await;
        }
        // Places apart take time to reach, on foot or by what anyone can take.
        let trip = match self.stored_place(uid).await? {
            Some(from) if from != target.id => {
                self.scene_trip(&from, &target.id, TravelMeans::ON_FOOT, false)
                    .await
            }
            _ => None,
        };
        self.set_place(uid, &target.id, trip).await?;
        self.sync_with(Some((uid, "user_moved")), "sync").await?;
        self.view_for(uid).await
    }

    // ---- what turns call --------------------------------------------------

    /// `go_to`: she goes to `scene` together with the user of `chat`.
    pub(crate) async fn novel_go_together(&self, chat: &Chat, user: &User, scene: &str) -> String {
        let Some(target) = self.scene(scene) else {
            return "There is no such place.".into();
        };
        if self.her_scene().as_deref() == Some(target.id.as_str()) {
            return format!("You are already at {}.", target.name);
        }
        let now = self.now();
        let block = self.life().block_at(now);
        let trip = match self.her_scene() {
            Some(from) => {
                let means = self.config().character.travel;
                self.scene_trip(&from, &target.id, means, true).await
            }
            None => None,
        };
        if let Ok(mut t) = self.inner.novel.her.lock() {
            t.together = Some(Together {
                scene: target.id.clone(),
                chat_id: chat.id,
                user_id: user.id,
                until: block.end,
                last_activity: now,
            });
            t.left = None;
            t.current = Some(target.id.clone());
            t.leaving_since = None;
            t.trip = trip.clone();
        }
        self.save_her();
        let r = async {
            self.set_place(user.id, &target.id, trip.clone()).await?;
            self.sync_with(Some((user.id, "together")), "sync").await
        }
        .await;
        match r {
            Ok(()) if trip.is_some() => {
                let t = trip
                    .as_ref()
                    .map(|t| (t.mode.phrase(), t.minutes()))
                    .unwrap_or_default();
                format!(
                    "You and {} set off for {} {}; you get there in about {} minutes. Keep talking on the way.",
                    user.display_name, target.name, t.0, t.1
                )
            }
            Ok(()) => format!(
                "You and {} are now at {}. Carry on talking there.",
                user.display_name, target.name
            ),
            Err(e) => {
                tracing::warn!(error = %e, "go_to failed");
                "You could not go there right now.".into()
            }
        }
    }

    /// She left a conversation in person: away for a while after the grace.
    pub(crate) fn novel_left(&self, now: DateTime<Utc>, grace: Duration) {
        if let Ok(mut t) = self.inner.novel.her.lock() {
            let from = now + grace;
            t.left = Some(Left {
                from,
                until: from + Duration::minutes(AWAY_AFTER_LEAVING_MIN),
            });
            if let Some(g) = t.together.as_mut() {
                g.until = g.until.min(from);
            }
        }
        self.save_her();
    }

    /// Something was said in a novel chat; a walk together goes on.
    pub(crate) fn novel_touch(&self, chat: ChatId, now: DateTime<Utc>) {
        let touched = self
            .inner
            .novel
            .her
            .lock()
            .map(|mut t| match t.together.as_mut() {
                Some(g) if g.chat_id == chat => {
                    g.last_activity = g.last_activity.max(now);
                    true
                }
                _ => false,
            })
            .unwrap_or(false);
        if touched {
            self.save_her();
        }
    }

    /// `go_to` for a novel chat while she is with the user and awake.
    pub(crate) async fn go_to_tool(&self, chat: &Chat) -> Option<ToolSpec> {
        let uid = chat.user_id?;
        let her = self.her_scene()?;
        if self.her_asleep(self.now()) || !self.colocated(uid).await.ok()? {
            return None;
        }
        let others: Vec<Scene> = self.scenes().into_iter().filter(|s| s.id != her).collect();
        if others.is_empty() {
            return None;
        }
        let ids: Vec<&str> = others.iter().map(|s| s.id.as_str()).collect();
        let list = others
            .iter()
            .map(|s| {
                let d = oshi_core::text::truncate_chars(s.description.trim(), 120);
                if d.is_empty() {
                    format!("{}: {}", s.id, s.name)
                } else {
                    format!("{}: {} ({d})", s.id, s.name)
                }
            })
            .collect::<Vec<_>>()
            .join("; ");
        Some(ToolSpec {
            name: crate::tools::GO_TO.into(),
            description: format!(
                "Walk somewhere else together with the person you are with. Call it as soon as you both agree to go: nothing moves until you call it. Places: {list}."
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "scene": {"type": "string", "enum": ids, "description": "Where to go"}
                },
                "required": ["scene"]
            }),
            owner: ToolOwner::Engine,
            feature: Some(feature::NOVEL.into()),
        })
    }

    /// Her strongest emotion changed: novel chats in person show the
    /// expression mapped to it in `avatar.emotion_expressions`.
    pub(crate) fn novel_emotion_expression(&self, state: &EmotionState) {
        let Some((emotion, _)) = state.dominant() else {
            return;
        };
        let cfg = self.config();
        let Some(expr) = cfg
            .avatar
            .emotion_expressions
            .get(emotion.as_str())
            .cloned()
        else {
            return;
        };
        let engine = self.clone();
        tokio::spawn(async move {
            let Some(model) = engine.avatar_active() else {
                return;
            };
            if !model.expressions.contains(&expr) {
                return;
            }
            let now = engine.now();
            let idle = Duration::minutes(engine.config().memory.session_idle_minutes.max(1) as i64);
            let chats: Vec<(ChatId, UserId)> = engine
                .inner
                .sessions
                .lock()
                .map(|s| {
                    s.values()
                        .filter(|s| is_novel(&s.chat.platform) && now - s.last_activity < idle)
                        .filter_map(|s| s.chat.user_id.map(|u| (s.chat.id, u)))
                        .collect()
                })
                .unwrap_or_default();
            for (chat_id, uid) in chats {
                let present = engine
                    .inner
                    .novel
                    .views
                    .lock()
                    .map(|v| v.get(&uid).is_some_and(|v| v.present))
                    .unwrap_or(false);
                let user = engine
                    .inner
                    .db
                    .call(move |c| users::get(c, &uid))
                    .await
                    .ok()
                    .flatten();
                let on = user.is_some_and(|u| engine.feature_enabled(&u, feature::AVATAR));
                if present && on {
                    let act = crate::avatar::Act {
                        expression: Some(expr.clone()),
                        ..Default::default()
                    };
                    engine.publish_animation(chat_id, uid, act);
                }
            }
        });
    }

    pub(crate) fn publish_animation(&self, chat_id: ChatId, uid: UserId, act: crate::avatar::Act) {
        let start_at = self.now() + Duration::milliseconds(START_DELAY_MS);
        // She keeps an outfit she changed into.
        if let (Some(skin), Some(a)) = (&act.skin, self.avatar_active()) {
            let (engine, skin) = (self.clone(), skin.clone());
            tokio::spawn(async move {
                if let Err(e) = engine.set_outfit(&a.id, Some(&skin)).await {
                    tracing::warn!(error = %e, "could not keep her outfit");
                }
            });
        }
        self.inner.bus.publish(
            Audience::User(uid),
            EngineEvent::Animation {
                chat_id,
                motion: act.motion,
                expression: act.expression,
                tracks: act
                    .tracks
                    .into_iter()
                    .map(|(track, animation)| oshi_core::event::TrackPart { track, animation })
                    .collect(),
                skin: act.skin,
                start_at,
                duration_ms: act.duration_ms,
            },
        );
    }
}

/// A scene as sent to `POST /v1/scenes` and `PUT /v1/scenes/{id}`.
#[derive(Debug, Clone, Deserialize)]
pub struct SceneInput {
    /// Only for create; made from the name when missing.
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub kind: scenes::SceneKind,
    #[serde(default)]
    pub background: Option<MediaId>,
    #[serde(default)]
    pub background_night: Option<MediaId>,
    #[serde(default)]
    pub activities: Vec<String>,
    #[serde(default)]
    pub public: bool,
    /// Defaults to after the last scene on create, and to the old value on update.
    #[serde(default)]
    pub order: Option<i64>,
    /// Id of the place the scene is at.
    #[serde(default)]
    pub place: Option<String>,
}

impl Engine {
    async fn check_background(&self, id: Option<MediaId>) -> Result<()> {
        let Some(id) = id else {
            return Ok(());
        };
        let rec = self
            .media(id)
            .await?
            .ok_or_else(|| Error::invalid(format!("background: no media {id}")))?;
        if !rec.mime.starts_with("image/") {
            return Err(Error::invalid(format!(
                "background: media {id} is {}, not an image",
                rec.mime
            )));
        }
        Ok(())
    }

    async fn pin(&self, ids: Vec<MediaId>, pinned: bool) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.inner
            .db
            .call(move |c| {
                let album: Vec<MediaId> = oshi_store::media::album(c)?
                    .into_iter()
                    .map(|e| e.media_id)
                    .collect();
                for id in &ids {
                    // Album photos stay pinned whatever scenes do.
                    if pinned || !album.contains(id) {
                        oshi_store::media::set_pinned(c, id, pinned)?;
                    }
                }
                Ok(())
            })
            .await
    }

    /// Unpins backgrounds no scene uses any more.
    async fn release(&self, old: Vec<MediaId>) -> Result<()> {
        let used: Vec<MediaId> = self.scenes().iter().flat_map(|s| s.media()).collect();
        let free: Vec<MediaId> = old.into_iter().filter(|m| !used.contains(m)).collect();
        self.pin(free, false).await
    }

    async fn store_scene(&self, scene: Scene, old: Option<Scene>) -> Result<SceneOut> {
        scene.validate()?;
        if let Some(p) = &scene.place
            && self.place(p).is_none()
        {
            return Err(Error::invalid(format!("there is no place `{p}`")));
        }
        self.check_background(scene.background).await?;
        self.check_background(scene.background_night).await?;
        scenes::save(&self.inner.paths, &scene)?;
        self.pin(scene.media(), true).await?;
        if let Some(old) = old {
            self.release(old.media()).await?;
        }
        self.sync_with(None, "scene_edited").await?;
        self.scene_out(scene).await
    }

    pub async fn scene_create(&self, input: SceneInput) -> Result<SceneOut> {
        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => {
                if scenes::exists(&self.inner.paths, id) {
                    return Err(Error::conflict(format!("scene {id} already exists")));
                }
                id.to_string()
            }
            None => {
                let base = oshi_core::text::slugify(&input.name).unwrap_or_else(|| "scene".into());
                let mut id = base.clone();
                let mut n = 2;
                while scenes::exists(&self.inner.paths, &id) {
                    let suffix = format!("-{n}");
                    id = format!("{}{suffix}", &base[..base.len().min(40 - suffix.len())]);
                    n += 1;
                }
                id
            }
        };
        let order = input
            .order
            .unwrap_or_else(|| self.scenes().iter().map(|s| s.order).max().unwrap_or(0) + 10);
        let scene = Scene {
            id,
            name: input.name.trim().to_string(),
            description: input.description.trim().to_string(),
            kind: input.kind,
            background: input.background,
            background_night: input.background_night,
            activities: clean_activities(input.activities),
            public: input.public,
            order,
            place: clean_place(input.place),
        };
        self.store_scene(scene, None).await
    }

    pub async fn scene_update(&self, id: &str, input: SceneInput) -> Result<SceneOut> {
        let old = self
            .scene(id)
            .ok_or_else(|| Error::not_found(format!("scene {id}")))?;
        if let Some(other) = input.id.as_deref().filter(|i| *i != id) {
            return Err(Error::invalid(format!(
                "a scene keeps its id ({id}); create `{other}` and delete this one to rename it"
            )));
        }
        let scene = Scene {
            id: old.id.clone(),
            name: input.name.trim().to_string(),
            description: input.description.trim().to_string(),
            kind: input.kind,
            background: input.background,
            background_night: input.background_night,
            activities: clean_activities(input.activities),
            public: input.public,
            order: input.order.unwrap_or(old.order),
            place: clean_place(input.place),
        };
        self.store_scene(scene, Some(old)).await
    }

    pub async fn scene_delete(&self, id: &str) -> Result<bool> {
        let Some(old) = self.scene(id) else {
            return Ok(false);
        };
        scenes::delete(&self.inner.paths, id)?;
        self.release(old.media()).await?;
        self.sync_with(None, "scene_edited").await?;
        Ok(true)
    }

    /// A scene background by signed token, for `<img>` and CSS.
    pub async fn background_file(&self, token: &str) -> Result<(Vec<u8>, String)> {
        let nf = || Error::not_found("no such background");
        let id: MediaId = self
            .verify_file(FileKind::Background, token)
            .await
            .and_then(|s| s.parse().ok())
            .ok_or_else(nf)?;
        let rec = self.media(id).await?.ok_or_else(nf)?;
        if !rec.mime.starts_with("image/") || !crate::media::servable_mime(&rec.mime) {
            return Err(nf());
        }
        Ok((self.media_bytes(&id).await?, rec.mime))
    }
}

fn clean_place(p: Option<String>) -> Option<String> {
    p.map(|p| p.trim().to_string()).filter(|p| !p.is_empty())
}

fn clean_activities(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in list {
        let a = a.trim().to_string();
        if !a.is_empty() && !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

/// Whether two people in the same scene see each other: neither is on the
/// way, or both are on the same walk.
fn meets(user: Option<&Trip>, her: Option<&Trip>) -> bool {
    match (user, her) {
        (None, None) => true,
        (Some(a), Some(b)) => a.same(b),
        _ => false,
    }
}

pub(crate) fn trip_view(t: &Trip, scenes: &[Scene]) -> TripView {
    let name = |id: &str| {
        scenes
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| id.to_string())
    };
    TripView {
        from: t.from.clone(),
        from_name: name(&t.from),
        to: t.to.clone(),
        to_name: name(&t.to),
        mode: t.mode.as_str().to_string(),
        depart_at: t.depart,
        arrive_at: t.arrive,
        together: t.together,
    }
}
