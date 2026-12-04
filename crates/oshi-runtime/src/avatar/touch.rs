//! Touching her avatar in novel mode. The page plays the rig's reaction at
//! once; the engine notes what happened in the novel chat (an engine note,
//! never memory) and lets her answer it like a message, at most once per
//! `avatar.touch_cooldown_seconds`.

use chrono::Duration;
use oshi_core::ids::{MessageId, UserId};
use oshi_core::message::{Origin, Role, StoredMessage};
use oshi_core::platform::Platform;
use oshi_core::{Error, Result, feature};
use oshi_store::{chats, users};
use serde::{Deserialize, Serialize};

use super::{Avatar, AvatarKind};
use crate::Engine;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gesture {
    Tap,
    /// A stroke back and forth over an area.
    Pat,
}

/// What `POST /v1/novel/touch` answers.
#[derive(Debug, Clone, Serialize)]
pub struct TouchOutcome {
    /// She was told and will react.
    pub told: bool,
    /// Seconds until a touch reaches her again, when it did not now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wait_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Avatar {
    /// Areas a user can touch: Live2D hit areas, Spine bounding boxes.
    pub fn touch_areas(&self) -> Vec<String> {
        match self.kind {
            AvatarKind::Spine => {
                let mut out: Vec<String> = Vec::new();
                for s in self.shown() {
                    for b in s.rig.iter().flat_map(|r| &r.bounding_boxes) {
                        if !out.contains(b) {
                            out.push(b.clone());
                        }
                    }
                }
                out
            }
            _ => self.hit_areas.clone(),
        }
    }
}

/// The body part an area name means: `Touch_Head` and `HitAreaHead` are
/// `head`. Empty when the name says nothing (`Touch_Point`).
pub fn area_word(area: &str) -> String {
    let mut w: String = area
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_lowercase();
    for junk in [
        "touch", "hitarea", "hit", "area", "box", "point", "collider",
    ] {
        w = w.replace(junk, "");
    }
    w
}

/// "Ana patted your head." for her.
pub fn note_text(user: &str, area: &str, g: Gesture) -> String {
    let word = area_word(area);
    let verb = match g {
        Gesture::Tap => "tapped",
        Gesture::Pat => "patted",
    };
    if word.is_empty() || word == "body" {
        format!("{user} {verb} you.")
    } else {
        format!("{user} {verb} your {word}.")
    }
}

impl Engine {
    /// A user touched her avatar on the novel page.
    pub async fn avatar_touch(&self, uid: UserId, area: &str, g: Gesture) -> Result<TouchOutcome> {
        let user = self
            .inner
            .db
            .call(move |c| users::get(c, &uid))
            .await?
            .ok_or_else(|| Error::not_found("user"))?;
        if !self.feature_enabled(&user, feature::NOVEL)
            || !self.feature_enabled(&user, feature::AVATAR)
        {
            return Err(Error::forbidden("avatars are off for this user"));
        }
        let avatar = self
            .avatar_active()
            .ok_or_else(|| Error::invalid("there is no avatar"))?;
        if !avatar.touch_areas().iter().any(|a| a == area) {
            return Err(Error::invalid(format!(
                "`{area}` is not a touch area of her avatar"
            )));
        }
        let now = self.now();
        let out = self.avatar_touch_now(&user, area, g, now).await;
        if let Some(d) = self.inner.debug.log.when_on() {
            let what = match &out {
                Ok(o) if o.told => "she will react".to_string(),
                Ok(TouchOutcome {
                    wait_secs: Some(w), ..
                }) => format!("cooling down, {w} s left"),
                Ok(_) => "she is not there or asleep".to_string(),
                Err(e) => format!("failed: {e}"),
            };
            d.record(
                oshi_core::debug::kind::TOUCH,
                Some(uid),
                None,
                format!("{} {:?} {area}: {what}", user.display_name, g),
                serde_json::json!({ "area": area, "word": area_word(area), "gesture": g,
                                    "avatar": avatar.id, "outcome": out.as_ref().ok() }),
            );
        }
        out
    }

    async fn avatar_touch_now(
        &self,
        user: &oshi_core::user::User,
        area: &str,
        g: Gesture,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<TouchOutcome> {
        let uid = user.id;
        if !self.colocated(uid).await? || self.her_asleep(now) {
            return Ok(TouchOutcome {
                told: false,
                wait_secs: None,
                note: None,
            });
        }
        let cooldown = Duration::seconds(self.config().avatar.touch_cooldown_seconds as i64);
        {
            let mut last = self
                .inner
                .novel
                .touched_at
                .lock()
                .map_err(|_| Error::internal("touch lock"))?;
            if let Some(at) = last.get(&uid)
                && now - *at < cooldown
            {
                let wait = (cooldown - (now - *at)).num_seconds().max(1) as u64;
                return Ok(TouchOutcome {
                    told: false,
                    wait_secs: Some(wait),
                    note: None,
                });
            }
            last.insert(uid, now);
        }
        let name = oshi_core::text::clean_name(&user.display_name);
        let note = note_text(&name, area, g);
        let chat = self.novel_chat(uid).await?;
        let platform = Platform::new(Platform::NOVEL);
        // Engine text: kept for the record and the backlog, never memory.
        let msg = StoredMessage {
            id: MessageId::new(),
            chat_id: chat.id,
            user_id: Some(uid),
            role: Role::User,
            origin: Origin::Engine,
            platform: platform.clone(),
            content: note.clone(),
            created_at: now,
            external_id: None,
            meta: serde_json::json!({ "touch": { "area": area, "gesture": g } }),
        };
        let row = msg.clone();
        self.inner
            .db
            .call(move |c| chats::insert_message(c, &row))
            .await?;
        if let Ok(mut t) = self.inner.novel.touches.lock() {
            t.entry(chat.id).or_default().push(note.clone());
        }
        self.note_activity(uid, &platform, now).await;
        self.schedule_reply(chat.id, uid, &platform, msg.id).await?;
        tracing::info!(user = %name, area, "touched her");
        Ok(TouchOutcome {
            told: true,
            wait_secs: None,
            note: Some(note),
        })
    }

    /// Whether a touch waits for her reaction in a chat.
    pub(crate) fn has_touches(&self, chat: &oshi_core::ids::ChatId) -> bool {
        self.inner
            .novel
            .touches
            .lock()
            .is_ok_and(|t| t.get(chat).is_some_and(|v| !v.is_empty()))
    }

    /// Touches she has not reacted to yet in a chat, oldest first.
    pub(crate) fn take_touches(&self, chat: &oshi_core::ids::ChatId) -> Vec<String> {
        self.inner
            .novel
            .touches
            .lock()
            .ok()
            .and_then(|mut t| t.remove(chat))
            .unwrap_or_default()
    }
}
