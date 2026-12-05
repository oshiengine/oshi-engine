//! Where a person said they are going, or where she saw them go in novel
//! mode. One short-lived note per person, kept in the settings table
//! (`users.whereabouts.<user id>`) and shown in her prompt until it runs
//! out, the end they named passes, something newer replaces it, or they
//! come to stand in front of her again.
//!
//! This is not long memory: what the person said is in the chat log and
//! reaches memory the normal way.

use chrono::{DateTime, Datelike, Duration, Utc};
use oshi_core::feature;
use oshi_core::ids::UserId;
use oshi_core::platform::Platform;
use oshi_core::text::fold_words;
use oshi_core::tool::{ToolOwner, ToolSpec};
use oshi_core::user::User;
use oshi_store::{settings, users};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::Engine;
use crate::prompt::seen_at;
use crate::scenes::{Scene, SceneKind};

const PREFIX: &str = "users.whereabouts.";
/// A note without an end runs out after this long.
pub const NOTE_HOURS: i64 = 3;
/// Seeing someone walk off with no destination does not replace what they
/// said this recently.
const SAID_WINS_MINUTES: i64 = 60;

pub(crate) fn whereabouts_key(user: &UserId) -> String {
    format!("{PREFIX}{user}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhereSource {
    /// They told her.
    Said,
    /// She watched them walk off in novel mode.
    Seen,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Whereabouts {
    pub source: WhereSource,
    /// The place in their words, or the scene's name when it is a scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// Novel mode scene id, when the place is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    /// Id of a place she knows, when the words name one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place_id: Option<String>,
    /// Seen: the scene they left, when she could not see where they went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    /// Where they said it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
    pub at: DateTime<Utc>,
    /// The end they named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
}

pub const NOTE_WHEREABOUTS: &str = "note_whereabouts";

/// Added to the appraisal instructions in private chats: the same call
/// catches where the person said they were going when she did not note
/// it in her reply.
pub(crate) const GOING_RULE: &str = "\n- Also add \"going\": when the user says in this exchange where they themselves are going or will be now or in the next hours, {\"place\": \"the place in their words\", \"until\": \"HH:MM if they said when they leave there, else empty\"}; otherwise null. A question about a place, or about where she goes, is not where they are going.";

/// Words of `s`, lowercased, at least three letters long.
fn long_words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_lowercase)
        .collect()
}

pub fn whereabouts_tool() -> ToolSpec {
    ToolSpec {
        name: NOTE_WHEREABOUTS.into(),
        description: "Call this whenever the person you are talking with says where they are going or where they will be (\"I'm going to the park now\", \"at work until 6\"), so you know later where they are. Call it together with your reply.".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "place": {"type": "string", "description": "Where they are going, in a few words, e.g. the park"},
                "until": {"type": "string", "description": "When they will leave there, as HH:MM, only if they said"}
            },
            "required": ["place"]
        }),
        owner: ToolOwner::Engine,
        feature: Some(feature::MEMORY.into()),
    }
}

/// A time of day like `18:00`, `18.30`, `18`, `6pm` or `6:30 pm`, as the
/// next time it comes after `now` in `tz`. Without am or pm, `6` is
/// whichever of 6:00 and 18:00 comes first. A time in a spring-forward gap
/// moves forward. RFC 3339 times are taken as is, up to 14 days ahead.
pub fn parse_until(text: &str, now: DateTime<Utc>, tz: chrono_tz::Tz) -> Option<DateTime<Utc>> {
    let t = text.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }
    if let Ok(at) = DateTime::parse_from_rfc3339(&t) {
        let at = at.with_timezone(&Utc);
        return (at > now && at - now <= Duration::days(14)).then_some(at);
    }
    let (body, pm) = if let Some(b) = t.strip_suffix("pm") {
        (b.trim(), Some(true))
    } else if let Some(b) = t.strip_suffix("am") {
        (b.trim(), Some(false))
    } else {
        (t.trim_end_matches('h').trim(), None)
    };
    let mut parts = body.splitn(2, [':', '.']);
    let hour = parts.next()?.trim();
    let mut h: u32 = hour.parse().ok()?;
    let m: u32 = match parts.next() {
        Some(m) => m.trim().parse().ok()?,
        None => 0,
    };
    let mut hours = vec![h];
    match pm {
        Some(_) if !(1..=12).contains(&h) => return None,
        Some(true) if h < 12 => h += 12,
        Some(false) if h == 12 => h = 0,
        Some(_) => {}
        None if (1..12).contains(&h) && !hour.starts_with('0') => hours.push(h + 12),
        None => {}
    }
    if pm.is_some() {
        hours = vec![h];
    }
    let local = now.with_timezone(&tz);
    let mut best: Option<DateTime<Utc>> = None;
    for h in hours {
        for day in 0..2 {
            let date = local.date_naive() + Duration::days(day);
            if let Some(at) = oshi_core::time::local_at(tz, date, h, m)
                && at > now
            {
                if best.is_none_or(|b| at < b) {
                    best = Some(at);
                }
                break;
            }
        }
    }
    best
}

/// The scene whose name or id the place names, e.g. "the park" for Park.
pub fn scene_for<'a>(place: &str, scenes: &'a [Scene]) -> Option<&'a Scene> {
    let p = fold_words(place);
    if p.is_empty() {
        return None;
    }
    // Every word of the scene's name (or id) appears in what they said.
    scenes.iter().find(|s| {
        [fold_words(&s.name), fold_words(&s.id)]
            .iter()
            .any(|n| !n.is_empty() && n.iter().all(|w| p.contains(w)))
    })
}

/// Scenes outdoors, where she can watch someone walk off to the next place.
fn outdoors(s: &Scene) -> bool {
    matches!(s.kind, SceneKind::Park | SceneKind::Street)
}

impl Engine {
    /// What she knows of where `user` is, while it holds.
    pub async fn whereabouts(&self, user: UserId) -> Option<Whereabouts> {
        let key = whereabouts_key(&user);
        let w: Option<Whereabouts> = self
            .inner
            .db
            .call(move |c| settings::get(c, &key))
            .await
            .ok()
            .flatten();
        let w = w?;
        if w.expires_at <= self.now() {
            self.clear_whereabouts(user).await;
            return None;
        }
        Some(w)
    }

    async fn set_whereabouts(&self, user: UserId, w: &Whereabouts) {
        let key = whereabouts_key(&user);
        let now = self.now();
        let w = w.clone();
        if let Err(e) = self
            .inner
            .db
            .call(move |c| settings::set(c, &key, &w, now))
            .await
        {
            tracing::warn!(error = %e, "could not save where someone is");
        }
    }

    pub(crate) async fn clear_whereabouts(&self, user: UserId) {
        let key = whereabouts_key(&user);
        if let Err(e) = self.inner.db.call(move |c| settings::delete(c, &key)).await {
            tracing::warn!(error = %e, "could not clear where someone is");
        }
    }

    /// `note_whereabouts`: they told her where they are going.
    pub(crate) async fn note_said(
        &self,
        user: &User,
        platform: &Platform,
        place: &str,
        until: &str,
    ) -> String {
        let place = oshi_core::text::truncate_chars(
            &place.split_whitespace().collect::<Vec<_>>().join(" "),
            80,
        );
        let place = oshi_core::text::clean_name(&place);
        if place.is_empty() {
            return "Say where they are going.".into();
        }
        let now = self.now();
        let tz = user
            .timezone
            .as_deref()
            .and_then(|t| t.parse().ok())
            .unwrap_or_else(|| self.config().character.tz());
        let until = parse_until(until, now, tz);
        let scenes = self.scenes();
        // Only places they may know of: an address they give that is
        // someone else's home stays in their words.
        let who =
            crate::contacts::Asker::in_chat(Some(user), oshi_core::platform::ChatKind::Private);
        let (places, _) = self.places_for(&who).await;
        // A scene by its name, else a place she knows and the scene at it.
        // "Home" and "work" are theirs, not hers.
        let known = oshi_travel::place::role_of(&place)
            .is_none()
            .then(|| oshi_travel::place::find(&places, &place))
            .flatten();
        let scene = scene_for(&place, &scenes).or_else(|| {
            let id = known.map(|p| p.id.as_str())?;
            scenes.iter().find(|s| s.place.as_deref() == Some(id))
        });
        let place_id = scene
            .and_then(|s| s.place.clone())
            .or_else(|| known.map(|p| p.id.clone()));
        let name = match (scene, known) {
            (Some(s), _) => s.name.clone(),
            (None, Some(p)) => p.name.clone(),
            (None, None) => place,
        };
        let w = Whereabouts {
            source: WhereSource::Said,
            place: Some(name),
            scene: scene.map(|s| s.id.clone()),
            place_id,
            left: None,
            platform: Some(platform.clone()),
            at: now,
            until,
            expires_at: until.unwrap_or(now + Duration::hours(NOTE_HOURS)),
        };
        self.set_whereabouts(user.id, &w).await;
        tracing::debug!(user = %user.id, place = ?w.place, "noted where someone is going");
        let end = until
            .map(|u| {
                format!(
                    " until {}",
                    u.with_timezone(&self.config().character.tz())
                        .format("%H:%M")
                )
            })
            .unwrap_or_default();
        format!(
            "Noted: {} is going to {}{end}.",
            user.display_name,
            w.place.as_deref().unwrap_or_default()
        )
    }

    /// They spoke in novel mode: a note naming another place is over.
    pub(crate) async fn novel_spoke(&self, user: UserId) {
        let Some(w) = self.whereabouts(user).await else {
            return;
        };
        let here = self.stored_place(user).await.ok().flatten();
        if here.is_none() || w.scene != here {
            self.clear_whereabouts(user).await;
        }
    }

    /// The appraisal found where they said they were going. Kept only when
    /// a word of the place is in what they wrote, and when she did not
    /// note it herself during the turn.
    pub(crate) async fn whereabouts_from_appraisal(
        &self,
        user: UserId,
        platform: &Platform,
        said_at: DateTime<Utc>,
        user_text: &str,
        v: &serde_json::Value,
    ) {
        let Some(going) = v.get("going").filter(|g| g.is_object()) else {
            return;
        };
        let text = |k: &str| {
            going
                .get(k)
                .and_then(|x| x.as_str())
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        let place = text("place");
        let said = long_words(user_text);
        if place.is_empty() || !long_words(&place).iter().any(|w| said.contains(w)) {
            return;
        }
        if self
            .whereabouts(user)
            .await
            .is_some_and(|w| w.at >= said_at)
        {
            return;
        }
        let Ok(Some(u)) = self.inner.db.call(move |c| users::get(c, &user)).await else {
            return;
        };
        tracing::debug!(user = %u.display_name, place, "noted where someone is going after the reply");
        self.note_said(&u, platform, &place, &text("until")).await;
    }

    /// She watched `user` walk off from `from` to `to` in novel mode. From
    /// outdoors she sees where they go; from indoors only that they left.
    pub(crate) async fn note_seen(&self, user: UserId, from: &Scene, to: &Scene) {
        let now = self.now();
        let w = if outdoors(from) {
            Whereabouts {
                source: WhereSource::Seen,
                place: Some(to.name.clone()),
                scene: Some(to.id.clone()),
                place_id: to.place.clone(),
                left: None,
                platform: None,
                at: now,
                until: None,
                expires_at: now + Duration::hours(NOTE_HOURS),
            }
        } else {
            if self.whereabouts(user).await.is_some_and(|w| {
                w.source == WhereSource::Said && now - w.at < Duration::minutes(SAID_WINS_MINUTES)
            }) {
                return;
            }
            Whereabouts {
                source: WhereSource::Seen,
                place: None,
                scene: None,
                place_id: None,
                left: Some(from.name.clone()),
                platform: None,
                at: now,
                until: None,
                expires_at: now + Duration::hours(NOTE_HOURS),
            }
        };
        self.set_whereabouts(user, &w).await;
    }
}

/// The line in her prompt, e.g. "Ana said at 15:20 they were going to the
/// park and would be there until 18:00."
pub(crate) fn whereabouts_line(
    w: &Whereabouts,
    name: &str,
    now: DateTime<Utc>,
    tz: chrono_tz::Tz,
) -> String {
    let when = seen_at(w.at, now, tz);
    match (w.source, &w.place, &w.left) {
        (WhereSource::Said, Some(place), _) => {
            let until = w
                .until
                .map(|u| {
                    let local = u.with_timezone(&tz);
                    let day = if local.date_naive() == now.with_timezone(&tz).date_naive() {
                        String::new()
                    } else if local.date_naive().num_days_from_ce()
                        == now.with_timezone(&tz).date_naive().num_days_from_ce() + 1
                    {
                        " tomorrow".into()
                    } else {
                        format!(" on {}", local.format("%a"))
                    };
                    format!(" and would be there until {}{day}", local.format("%H:%M"))
                })
                .unwrap_or_default();
            format!("{name} said {when} they were going to {place}{until}.")
        }
        (WhereSource::Seen, Some(place), _) => {
            format!("You saw {name} walk off to {place} {when}.")
        }
        (WhereSource::Seen, None, Some(left)) => {
            format!("You saw {name} leave {left} {when}, but not where they went.")
        }
        _ => String::new(),
    }
}
