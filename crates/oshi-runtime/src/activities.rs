//! Her activities: things she does on top of her day plan (sushi at 8, a
//! film tonight, a run now). `oshi_life::planned` lays them out and puts
//! them over the plan; this module stores them, works out the trips there
//! and back, gives her the tools, moves them along on the life tick and
//! keeps a history per day.
//!
//! Activities are engine state, never memory text. What she says about
//! them in a chat reaches memory the normal way.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use chrono::{DateTime, Datelike, Duration, NaiveDate, SubsecRound, Utc, Weekday};
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::feature;
use oshi_core::ids::{ActivityId, ChatId, ContactId, UserId};
use oshi_core::platform::ChatKind;
use oshi_core::text::{clean_name, fold_words, truncate_chars};
use oshi_core::tool::{ToolOwner, ToolSpec};
use oshi_core::user::User;
use oshi_core::{Error, Result};
use oshi_life::{
    Activity, ActivityPlace, ActivityStatus, Companion, DecidedBy, Decider, Draft, Leg, LifeSim,
    PlannedActivity, Step,
};
use oshi_store::activities::{self as store, ActivityRow};
use oshi_store::chats::Chat;
use oshi_travel::{Place, PlaceKind, PlaceRole};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::Engine;
use crate::contacts::Asker;
use crate::travel::TripRequest;

pub const START_ACTIVITY: &str = "start_activity";
pub const CHANGE_ACTIVITY: &str = "change_activity";
pub const ACTIVITY_HISTORY: &str = "activity_history";

/// Activities held in memory reach back this far.
const KEEP_BACK_DAYS: i64 = 2;
/// How far ahead she can plan.
pub const MAX_AHEAD_DAYS: i64 = 14;
/// Longest stay, in minutes.
pub const MAX_MINUTES: u32 = 720;
/// Parts at most.
pub const MAX_STEPS: usize = 8;
/// A route lookup for a trip gives up after this many seconds and guesses.
const LOOKUP_SECS: u64 = 6;
/// Under this she cannot keep chatting: starting it now is leaving.
const LEAVE_BELOW: f32 = 0.4;

/// Kinds offered in her tool, with a typical length in minutes.
pub const TOOL_KINDS: [(Activity, u32); 10] = [
    (Activity::Meal, 60),
    (Activity::Social, 120),
    (Activity::Outing, 120),
    (Activity::Exercise, 45),
    (Activity::Hobby, 90),
    (Activity::Errand, 40),
    (Activity::Chores, 30),
    (Activity::Free, 60),
    (Activity::Work, 120),
    (Activity::Study, 90),
];

fn typical_minutes(kind: Activity) -> u32 {
    TOOL_KINDS
        .iter()
        .find(|(k, _)| *k == kind)
        .map_or(60, |(_, m)| *m)
}

#[derive(Default)]
pub(crate) struct ActivityState {
    pub list: RwLock<Arc<Vec<PlannedActivity>>>,
    /// Status and part the tick saw last, for its events.
    pub seen: Mutex<HashMap<ActivityId, (ActivityStatus, Option<usize>)>>,
    /// When her tools last planned or changed something, per chat.
    pub by_tool: Mutex<HashMap<ChatId, DateTime<Utc>>>,
    /// One change at a time.
    pub write: tokio::sync::Mutex<()>,
}

/// What a new activity asks for.
#[derive(Debug, Clone)]
pub struct ActivityInput {
    pub title: String,
    pub kind: Activity,
    /// How long she is there, without the trips.
    pub minutes: u32,
    /// When she is there; `None` for now.
    pub at: Option<DateTime<Utc>>,
    pub place: Option<String>,
    /// Contacts who join; a user's contact has the user's id.
    pub with: Vec<ContactId>,
    /// Parts in order with their minutes; empty: one part, the title.
    pub steps: Vec<(String, u32)>,
    pub decided_by: DecidedBy,
    /// Names she does not know may be looked up as addresses.
    pub geocode: bool,
}

/// A change to an activity. Without `step` it is about the whole thing.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ActivityChange {
    #[serde(default)]
    pub title: Option<String>,
    /// New time she is there; the trips move with it.
    #[serde(default)]
    pub at: Option<DateTime<Utc>>,
    /// The stay, or with `step` that part.
    #[serde(default)]
    pub minutes: Option<u32>,
    #[serde(default)]
    pub step: Option<usize>,
    #[serde(default)]
    pub cancel: bool,
}

#[derive(Debug, Clone)]
pub enum ActivityError {
    Invalid(String),
    NotFound,
    /// It would overlap this one.
    Conflict(Box<PlannedActivity>),
    /// It is over or cancelled.
    Over,
}

impl ActivityError {
    pub fn into_error(self, tz: chrono_tz::Tz) -> Error {
        match self {
            ActivityError::Invalid(m) => Error::invalid(m),
            ActivityError::NotFound => Error::not_found("no such activity"),
            ActivityError::Conflict(a) => Error::conflict(format!(
                "it overlaps {} ({} to {}, id {})",
                a.summary(),
                hm(a.start, tz),
                hm(a.end, tz),
                a.id
            )),
            ActivityError::Over => Error::conflict("that activity is over or cancelled"),
        }
    }
}

/// A part as the API shows it, with free time between steps.
#[derive(Debug, Clone, Serialize)]
pub struct PartView {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub label: String,
    pub kind: Activity,
    /// Index in `steps`; null for free time.
    pub step: Option<usize>,
    pub travel: Option<String>,
    pub availability: f32,
}

/// An activity with its status now and its parts.
#[derive(Debug, Clone, Serialize)]
pub struct ActivityView {
    #[serde(flatten)]
    pub activity: PlannedActivity,
    pub parts: Vec<PartView>,
    /// The part running now, as an index in `parts`.
    pub current_part: Option<usize>,
    pub summary: String,
    /// For one of her own events: its kind, guests and how it went.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<oshi_store::life_events::LifeEventRow>,
}

/// One line of a day as she lived it.
#[derive(Debug, Clone, Serialize)]
pub struct HistoryEntry {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// `plan` (a block of her day plan) or `activity`.
    pub source: &'static str,
    pub kind: Activity,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<ActivityView>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Data {
    #[serde(default)]
    steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    place: Option<ActivityPlace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    moved_from: Option<DateTime<Utc>>,
    #[serde(default)]
    ended_early: bool,
}

fn to_row(a: &PlannedActivity) -> ActivityRow {
    let data = Data {
        steps: a.steps.clone(),
        place: a.place.clone(),
        platform: a.decided_by.platform.clone(),
        moved_from: a.moved_from,
        ended_early: a.ended_early,
    };
    ActivityRow {
        id: a.id,
        title: a.title.clone(),
        kind: a.kind.as_str().into(),
        start: a.start,
        end: a.end,
        status: a.status.as_str().into(),
        decided_by: a.decided_by.by.as_str().into(),
        user_id: a.decided_by.user_id,
        chat_id: a.decided_by.chat_id,
        data: serde_json::to_value(&data).unwrap_or_default(),
        with: a
            .with
            .iter()
            .map(|c| store::ActivityPerson {
                contact_id: c.contact_id,
                user_id: c.user_id,
                name: c.name.clone(),
            })
            .collect(),
        created_at: a.created_at,
        updated_at: a.updated_at,
    }
}

fn from_row(r: ActivityRow) -> Option<PlannedActivity> {
    let data: Data = serde_json::from_value(r.data).unwrap_or_default();
    Some(PlannedActivity {
        id: r.id,
        title: r.title,
        kind: Activity::parse(&r.kind)?,
        start: r.start,
        end: r.end,
        status: ActivityStatus::parse(&r.status)?,
        steps: data.steps,
        place: data.place,
        with: r
            .with
            .into_iter()
            .map(|p| Companion {
                contact_id: p.contact_id,
                user_id: p.user_id,
                name: p.name,
            })
            .collect(),
        decided_by: DecidedBy {
            by: Decider::parse(&r.decided_by).unwrap_or(Decider::Her),
            user_id: r.user_id,
            chat_id: r.chat_id,
            platform: data.platform,
        },
        created_at: r.created_at,
        updated_at: r.updated_at,
        moved_from: data.moved_from,
        ended_early: data.ended_early,
    })
}

pub(crate) fn hm(t: DateTime<Utc>, tz: chrono_tz::Tz) -> String {
    t.with_timezone(&tz).format("%H:%M").to_string()
}

/// "today", "tomorrow" or the weekday of `t`, seen from `now`.
pub(crate) fn day_word(t: DateTime<Utc>, now: DateTime<Utc>, tz: chrono_tz::Tz) -> String {
    let d = t.with_timezone(&tz).date_naive();
    let today = now.with_timezone(&tz).date_naive();
    if d == today {
        "today".into()
    } else if d == today + Duration::days(1) {
        "tomorrow".into()
    } else if d + Duration::days(1) == today {
        "yesterday".into()
    } else if (d - today).num_days().abs() < 7 {
        t.with_timezone(&tz).format("%A").to_string()
    } else {
        t.with_timezone(&tz).format("%A %-d %B").to_string()
    }
}

/// Words a model writes for "nothing here".
pub(crate) fn placeholder(s: &str) -> bool {
    matches!(
        s.trim().trim_matches(['.', '…']).to_lowercase().as_str(),
        "" | "none" | "null" | "n/a" | "na" | "no" | "nobody" | "nothing" | "-" | "empty" | "alone"
    )
}

/// An activity kind from a word: a plan kind, or a common word for one.
pub fn parse_kind(s: &str) -> Option<Activity> {
    let s = s.trim().to_lowercase();
    if let Some(a) = Activity::parse(&s) {
        return Some(a);
    }
    Some(match s.as_str() {
        "food" | "dinner" | "lunch" | "breakfast" | "eating" | "brunch" => Activity::Meal,
        "friends" | "party" | "date" | "call" | "visit" => Activity::Social,
        "movie" | "cinema" | "film" | "concert" | "museum" | "trip" | "walk" | "show" => {
            Activity::Outing
        }
        "sport" | "run" | "gym" | "workout" | "training" | "yoga" => Activity::Exercise,
        "shopping" | "errands" | "appointment" | "doctor" => Activity::Errand,
        "cleaning" | "housework" | "laundry" | "cooking" => Activity::Chores,
        "rest" | "relax" | "relaxing" | "break" => Activity::Free,
        "school" | "homework" | "studying" => Activity::Study,
        "job" | "working" | "shift" => Activity::Work,
        _ => return None,
    })
}

/// `h:m` and am/pm from text like `18:30`, `6.30pm`, `8`, `20h`.
pub(crate) fn time_of_day(t: &str) -> Option<(u32, u32, Option<bool>)> {
    let t = t.trim().trim_end_matches('.');
    let (body, pm) = if let Some(b) = t.strip_suffix("pm").or_else(|| t.strip_suffix("p.m")) {
        (b.trim(), Some(true))
    } else if let Some(b) = t.strip_suffix("am").or_else(|| t.strip_suffix("a.m")) {
        (b.trim(), Some(false))
    } else {
        (t.trim_end_matches('h').trim(), None)
    };
    let mut parts = body.splitn(2, [':', '.']);
    let h: u32 = parts.next()?.trim().parse().ok()?;
    let m: u32 = match parts.next() {
        Some(m) => m.trim().parse().ok()?,
        None => 0,
    };
    if h > 23 || m > 59 {
        return None;
    }
    let h = match pm {
        Some(_) if !(1..=12).contains(&h) => return None,
        Some(true) if h < 12 => h + 12,
        Some(false) if h == 12 => 0,
        _ => h,
    };
    Some((h, m, pm))
}

/// A clock time on `date`; one in a spring-forward gap moves forward.
pub(crate) fn local_at(
    tz: chrono_tz::Tz,
    date: NaiveDate,
    h: u32,
    m: u32,
) -> Option<DateTime<Utc>> {
    oshi_core::time::local_at(tz, date, h, m)
}

/// When an activity starts, from text she or the API wrote: `20:00`, `8pm`,
/// `8` (the next 8:00 or 20:00), `tonight at 9`, `tomorrow 18:30`,
/// `saturday 15:00`, `in 30 minutes`, `2026-12-05 20:00` or RFC 3339.
/// `None` when it is not a time or is not after `now`.
pub fn parse_when(text: &str, now: DateTime<Utc>, tz: chrono_tz::Tz) -> Option<DateTime<Utc>> {
    let raw = text.trim().to_lowercase();
    if raw.is_empty() {
        return None;
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(text.trim()) {
        let t = t.with_timezone(&Utc);
        return (t > now - Duration::minutes(1)).then_some(t);
    }
    let t = raw
        .replace(" o'clock", "")
        .split_whitespace()
        .filter(|w| !matches!(*w, "at" | "around" | "about" | "by" | "from" | "starting"))
        .collect::<Vec<_>>()
        .join(" ");
    // In 30 minutes, in an hour, in half an hour. Huge, negative or
    // non-finite numbers are not a time (`after_minutes`).
    if let Some(rest) = t.strip_prefix("in ") {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let (n, unit) = match words.as_slice() {
            ["half", "an", "hour", ..] | ["half", "hour", ..] => (30.0, "min".to_string()),
            ["an", "hour", ..] | ["one", "hour", ..] => (60.0, "min".to_string()),
            [n, unit, ..] => (n.parse::<f64>().ok()?, unit.to_string()),
            [n] => {
                let num: String = n.chars().take_while(|c| c.is_ascii_digit()).collect();
                let unit: String = n.chars().skip_while(|c| c.is_ascii_digit()).collect();
                (num.parse::<f64>().ok()?, unit)
            }
            _ => return None,
        };
        let mins = if unit.starts_with('h') { n * 60.0 } else { n };
        return oshi_core::time::after_minutes(now, mins);
    }
    let local = now.with_timezone(&tz);
    let today = local.date_naive();
    // A date written out: 2026-12-05 20:00 or 2026-12-05T20:00.
    if let Some(d) = t.get(..10)
        && let Ok(date) = NaiveDate::parse_from_str(d, "%Y-%m-%d")
    {
        let (h, m, _) = time_of_day(t[10..].trim_start_matches(['t', ' ']))?;
        return local_at(tz, date, h, m).filter(|x| *x > now);
    }
    let mut day: Option<NaiveDate> = None;
    let mut evening = false;
    // Hour when no clock time is given.
    let mut default_hour: Option<u32> = None;
    let mut words: Vec<&str> = Vec::new();
    for w in t.split_whitespace() {
        match w {
            "today" => day = Some(today),
            "tonight" => {
                day = Some(today);
                evening = true;
                default_hour = Some(20);
            }
            "tomorrow" => day = Some(today + Duration::days(1)),
            "evening" | "night" => {
                evening = true;
                default_hour = Some(20);
            }
            "afternoon" => {
                evening = true;
                default_hour = Some(15);
            }
            "pm" => evening = true,
            "morning" => default_hour = Some(9),
            "noon" | "midday" | "lunchtime" => default_hour = Some(12),
            "this" | "next" | "on" | "the" | "in" => {}
            _ => {
                let wd = match w.trim_end_matches(',') {
                    "monday" | "mon" => Some(Weekday::Mon),
                    "tuesday" | "tue" => Some(Weekday::Tue),
                    "wednesday" | "wed" => Some(Weekday::Wed),
                    "thursday" | "thu" => Some(Weekday::Thu),
                    "friday" | "fri" => Some(Weekday::Fri),
                    "saturday" | "sat" => Some(Weekday::Sat),
                    "sunday" | "sun" => Some(Weekday::Sun),
                    _ => None,
                };
                match wd {
                    Some(wd) => {
                        let ahead = (wd.num_days_from_monday() as i64
                            - today.weekday().num_days_from_monday() as i64)
                            .rem_euclid(7);
                        day = Some(today + Duration::days(ahead));
                    }
                    None => words.push(w),
                }
            }
        }
    }
    let clock = words.join("");
    match day {
        None => {
            if evening && let Some((h, m, None)) = time_of_day(&clock) {
                let h = if h < 12 { h + 12 } else { h };
                return crate::whereabouts::parse_until(&format!("{h}:{m:02}"), now, tz);
            }
            if clock.is_empty()
                && let Some(h) = default_hour
            {
                return crate::whereabouts::parse_until(&format!("{h:02}:00"), now, tz);
            }
            crate::whereabouts::parse_until(&clock, now, tz)
        }
        Some(mut date) => {
            let (mut h, m) = match time_of_day(&clock) {
                Some((h, m, pm)) => {
                    let h = match pm {
                        None if h < 12 && (evening || h < 7) => h + 12,
                        _ => h,
                    };
                    (h, m)
                }
                None if clock.is_empty() => {
                    (default_hour.unwrap_or(if evening { 20 } else { 9 }), 0)
                }
                None => return None,
            };
            if h > 23 {
                h -= 12;
            }
            let mut at = local_at(tz, date, h, m)?;
            // "saturday 15:00" said on a Saturday evening: next week.
            if at <= now
                && day != Some(today + Duration::days(1))
                && date.weekday() == today.weekday()
            {
                date += Duration::days(7);
                at = local_at(tz, date, h, m)?;
            }
            (at > now).then_some(at)
        }
    }
}

/// A date for her history: today, yesterday, a weekday (the last one), N
/// days ago, or `YYYY-MM-DD`.
pub fn parse_day(text: &str, now: DateTime<Utc>, tz: chrono_tz::Tz) -> Option<NaiveDate> {
    let t = text.trim().to_lowercase();
    let today = now.with_timezone(&tz).date_naive();
    if placeholder(&t) || t == "today" || t == "now" {
        return Some(today);
    }
    if let Ok(d) = NaiveDate::parse_from_str(&t, "%Y-%m-%d") {
        // Far-off years would only overflow the day math.
        return ((d - today).num_days().abs() <= 3660).then_some(d);
    }
    match t.as_str() {
        "yesterday" => return Some(today - Duration::days(1)),
        "tomorrow" => return Some(today + Duration::days(1)),
        _ => {}
    }
    let words: Vec<&str> = t.split_whitespace().collect();
    if let [n, "days", "ago"] = words.as_slice()
        && let Ok(n) = n.parse::<i64>()
    {
        return Some(today - Duration::days(n.clamp(0, 3650)));
    }
    let last = words.last().copied().unwrap_or_default();
    let wd = [
        ("monday", Weekday::Mon),
        ("tuesday", Weekday::Tue),
        ("wednesday", Weekday::Wed),
        ("thursday", Weekday::Thu),
        ("friday", Weekday::Fri),
        ("saturday", Weekday::Sat),
        ("sunday", Weekday::Sun),
    ]
    .iter()
    .find(|(n, _)| last.starts_with(&n[..3]) && n.starts_with(last))
    .map(|(_, w)| *w)?;
    let back = (today.weekday().num_days_from_monday() as i64 - wd.num_days_from_monday() as i64)
        .rem_euclid(7);
    Some(today - Duration::days(back))
}

/// Parts from text like "choosing from the menu 5; eating 60", or a JSON
/// list of `{title, minutes}` or such strings.
pub fn parse_steps(text: &str) -> Vec<(String, u32)> {
    let t = text.trim();
    if t.starts_with('[')
        && let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(t)
    {
        return items
            .iter()
            .filter_map(|v| match v {
                serde_json::Value::String(s) => parse_steps(s).into_iter().next(),
                serde_json::Value::Object(o) => {
                    let title = ["title", "name", "step", "what"]
                        .iter()
                        .find_map(|k| o.get(*k).and_then(|x| x.as_str()))?;
                    let minutes = ["minutes", "min", "duration", "length"]
                        .iter()
                        .find_map(|k| {
                            o.get(*k).and_then(|x| {
                                x.as_u64()
                                    .or_else(|| x.as_f64().map(|f| f.round() as u64))
                                    .or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))
                            })
                        })
                        .unwrap_or(15);
                    Some((title.to_string(), minutes as u32))
                }
                _ => None,
            })
            .map(|(t, m)| (clean_title(&t), m.clamp(1, MAX_MINUTES)))
            .filter(|(t, _)| !t.is_empty())
            .take(MAX_STEPS)
            .collect();
    }
    t.split([';', '\n', '|'])
        .filter_map(|item| {
            let item = item.trim();
            if item.is_empty() {
                return None;
            }
            let mut minutes: Option<u32> = None;
            let mut words = Vec::new();
            let tokens: Vec<&str> = item.split_whitespace().collect();
            let mut i = 0;
            while i < tokens.len() {
                let w =
                    tokens[i].trim_matches(|c: char| c == ',' || c == '(' || c == ')' || c == ':');
                let num: String = w.chars().take_while(|c| c.is_ascii_digit()).collect();
                if !num.is_empty() && minutes.is_none() {
                    let unit: String = w
                        .chars()
                        .skip_while(|c| c.is_ascii_digit())
                        .collect::<String>()
                        .to_lowercase();
                    let next = tokens
                        .get(i + 1)
                        .map(|n| n.trim_matches(|c: char| !c.is_alphabetic()).to_lowercase())
                        .unwrap_or_default();
                    let n: u32 = num.parse().unwrap_or(0);
                    let hours = unit.starts_with('h') || (unit.is_empty() && next.starts_with('h'));
                    minutes = Some(if hours { n * 60 } else { n });
                    if unit.is_empty()
                        && (next.starts_with("min") || next.starts_with('h') || next == "m")
                    {
                        i += 1;
                    }
                } else if !w.is_empty()
                    && !matches!(
                        w.to_lowercase().as_str(),
                        "-" | "for" | "min" | "mins" | "minutes"
                    )
                {
                    words.push(w);
                }
                i += 1;
            }
            let title = clean_title(&words.join(" "));
            (!title.is_empty()).then(|| (title, minutes.unwrap_or(15).clamp(1, MAX_MINUTES)))
        })
        .take(MAX_STEPS)
        .collect()
}

pub(crate) fn clean_title(s: &str) -> String {
    truncate_chars(
        clean_name(s)
            .trim_matches(|c: char| !c.is_alphanumeric() && c != ')' && c != '\'')
            .trim(),
        80,
    )
}

/// A part that is only the way there or back, which the engine adds itself.
fn is_trip(title: &str) -> bool {
    let w = fold_words(title);
    let has = |x: &str| w.iter().any(|y| y == x);
    let moving = [
        "walk",
        "walking",
        "drive",
        "driving",
        "bus",
        "train",
        "metro",
        "taxi",
        "commute",
        "travel",
        "travelling",
        "traveling",
        "ride",
        "cycling",
        "go",
        "going",
        "get",
        "getting",
        "head",
        "heading",
    ]
    .iter()
    .any(|x| has(x));
    moving && (has("there") || has("back") || has("home") || has("to"))
}

impl Engine {
    // ---- state ------------------------------------------------------------

    /// Activities held in memory: those that end after two days ago.
    pub fn activity_list(&self) -> Arc<Vec<PlannedActivity>> {
        self.inner
            .activities
            .list
            .read()
            .map(|l| l.clone())
            .unwrap_or_default()
    }

    /// Reads the activities that matter now and puts them in her day.
    pub(crate) async fn load_activities(&self) -> Result<()> {
        let since = self.now() - Duration::days(KEEP_BACK_DAYS);
        let rows = self
            .inner
            .db
            .call(move |c| store::ending_after(c, since))
            .await?;
        let list: Arc<Vec<PlannedActivity>> =
            Arc::new(rows.into_iter().filter_map(from_row).collect());
        if let Ok(mut l) = self.inner.activities.list.write() {
            *l = list.clone();
        }
        if let Ok(mut life) = self.inner.life.write() {
            *life = life.clone().with_activities(list);
        }
        self.load_events().await
    }

    /// One activity, from the database.
    pub async fn activity(&self, id: ActivityId) -> Result<Option<PlannedActivity>> {
        let row = self.inner.db.call(move |c| store::get(c, &id)).await?;
        Ok(row.and_then(from_row))
    }

    /// Activities overlapping `from..to`, cancelled ones included.
    pub async fn activities_between(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<PlannedActivity>> {
        let rows = self
            .inner
            .db
            .call(move |c| store::between(c, from, to))
            .await?;
        Ok(rows.into_iter().filter_map(from_row).collect())
    }

    /// The activity running now.
    pub fn current_activity(&self) -> Option<PlannedActivity> {
        self.life().activity_at(self.now()).cloned()
    }

    /// An activity with its status now and its parts.
    pub fn activity_view(&self, a: &PlannedActivity) -> ActivityView {
        let now = self.now();
        let life = self.life();
        let base = |k: Activity| life.availability_of(k);
        let parts: Vec<PartView> = a
            .parts()
            .into_iter()
            .map(|p| {
                let step = p.step.and_then(|i| a.steps.get(i));
                PartView {
                    availability: oshi_life::planned::part_availability(a, &p, &base),
                    label: a.part_label(&p),
                    kind: step.map_or(Activity::Free, |s| s.kind),
                    travel: step.and_then(|s| s.travel.clone()),
                    start: p.start,
                    end: p.end,
                    step: p.step,
                }
            })
            .collect();
        let current_part = (a.counts())
            .then(|| parts.iter().position(|p| p.start <= now && now < p.end))
            .flatten();
        let mut activity = a.clone();
        activity.status = a.status_at(now);
        ActivityView {
            summary: a.summary(),
            event: a.is_event().then(|| self.life_event(a.id)).flatten(),
            activity,
            parts,
            current_part,
        }
    }

    // ---- planning -----------------------------------------------------------

    /// Where she starts from at `t`: the place of the block of her week
    /// she is in, her workplace during work or study, else home.
    fn start_place(&self, life: &LifeSim, t: DateTime<Utc>) -> Option<Place> {
        let b = life.block_at(t);
        if b.planned.is_none()
            && let Some(p) = b
                .fixed
                .as_ref()
                .and_then(|f| f.place.as_deref())
                .and_then(|id| self.place(id))
        {
            return Some(p);
        }
        if matches!(b.activity, Activity::Work | Activity::Study)
            && b.planned.is_none()
            && let Some(w) = self.role_place(PlaceRole::Work)
        {
            return Some(w);
        }
        self.role_place(PlaceRole::Home)
    }

    /// Who the place of a new activity is named for: the person whose chat
    /// it came from, the owner for the API and CLI, and anyone at all for
    /// her own events, which she tells other people about.
    async fn asker_for(&self, d: &DecidedBy) -> Asker {
        match (d.by, d.user_id) {
            (Decider::Admin, _) => Asker::owner(),
            (Decider::Her | Decider::Caught, Some(u)) => {
                let user = self
                    .inner
                    .db
                    .call(move |c| oshi_store::users::get(c, &u))
                    .await
                    .ok()
                    .flatten();
                // Her tools and the appraisal run in private chats only.
                Asker::in_chat(user.as_ref(), ChatKind::Private)
            }
            _ => Asker::anyone(),
        }
    }

    /// The place an activity names for `who`, and the travel place behind
    /// it. A home they may not know stays a name with no trip.
    async fn activity_place(
        &self,
        text: &str,
        geocode: bool,
        who: &Asker,
    ) -> (ActivityPlace, Option<Place>) {
        let t = clean_name(text.trim());
        let scenes = self.scenes();
        if oshi_travel::place::role_of(&t) == Some(PlaceRole::Home) {
            let home = self.role_place(PlaceRole::Home);
            return (
                ActivityPlace {
                    id: home.as_ref().map(|p| p.id.clone()),
                    name: "home".into(),
                    scene: None,
                    home: true,
                },
                home,
            );
        }
        if let Some(s) = crate::whereabouts::scene_for(&t, &scenes) {
            let place = s.place.as_deref().and_then(|p| self.place(p));
            let home = s.kind == crate::scenes::SceneKind::HerHome
                || place.as_ref().is_some_and(|p| p.is_her(PlaceRole::Home));
            return (
                ActivityPlace {
                    id: s.place.clone(),
                    name: s.name.clone(),
                    scene: Some(s.id.clone()),
                    home,
                },
                place,
            );
        }
        let known = self
            .resolve(&t, Some(PlaceKind::Fictional), false, who)
            .await
            .ok();
        let found = match known {
            Some(p) => Some(p),
            None if geocode && self.config().travel.router().is_some() => tokio::time::timeout(
                std::time::Duration::from_secs(LOOKUP_SECS),
                self.resolve(&t, None, true, who),
            )
            .await
            .ok()
            .and_then(|r| r.ok()),
            None => None,
        };
        match found {
            Some(p) => {
                let scene = scenes
                    .iter()
                    .find(|s| !p.id.is_empty() && s.place.as_deref() == Some(p.id.as_str()))
                    .map(|s| s.id.clone());
                (
                    ActivityPlace {
                        id: (!p.id.is_empty()).then(|| p.id.clone()),
                        name: p.name.clone(),
                        scene,
                        home: p.is_her(PlaceRole::Home),
                    },
                    Some(p),
                )
            }
            None => (
                ActivityPlace {
                    id: None,
                    name: truncate_chars(&t, 80),
                    scene: None,
                    home: false,
                },
                None,
            ),
        }
    }

    /// The trip from one place to another with her means, leaving at `at`:
    /// a route that is kept or looked up within a few seconds, else the
    /// guess from the distance. `None` when there is no trip.
    pub(crate) async fn leg(
        &self,
        from: &Place,
        to: &Place,
        at: DateTime<Utc>,
        name: &str,
    ) -> Option<Leg> {
        if from.id == to.id && !from.id.is_empty() {
            return None;
        }
        let req = TripRequest {
            from: None,
            to: String::new(),
            mode: None,
            depart_at: Some(at),
            means: self.config().character.travel,
            learn: false,
        };
        let looked = tokio::time::timeout(
            std::time::Duration::from_secs(LOOKUP_SECS),
            self.journey_between(from, to, &req, true),
        )
        .await;
        let j = match looked {
            Ok(Ok(j)) => j,
            // Too slow: the kept route or the guess, with no request.
            Err(_) => self.journey_between(from, to, &req, false).await.ok()?,
            Ok(Err(_)) => return None,
        };
        let o = j.chosen()?;
        Some(Leg {
            minutes: o.minutes.clamp(1, 600),
            mode: o.mode.as_str().into(),
            to: name.to_string(),
        })
    }

    /// Plans a new activity, or starts it now. It is refused when it would
    /// overlap another one that is planned or running.
    pub async fn plan_activity(
        &self,
        input: ActivityInput,
    ) -> std::result::Result<(PlannedActivity, Vec<String>), ActivityError> {
        self.plan_activity_in(input, None).await
    }

    /// [`Self::plan_activity`]; with `within`, the whole activity, trips
    /// included, is moved and if needed shortened to fit in that stretch.
    pub(crate) async fn plan_activity_in(
        &self,
        input: ActivityInput,
        within: Option<(DateTime<Utc>, DateTime<Utc>)>,
    ) -> std::result::Result<(PlannedActivity, Vec<String>), ActivityError> {
        let _one = self.inner.activities.write.lock().await;
        // Whole seconds, as the database keeps them.
        let now = self.now().trunc_subsecs(0);
        let tz = self.config().character.tz();
        let title = clean_title(&input.title);
        if title.is_empty() {
            return Err(ActivityError::Invalid("Say what you will do.".into()));
        }
        let minutes = input.minutes.clamp(1, MAX_MINUTES);
        let stay_start = input.at.unwrap_or(now).max(now).trunc_subsecs(0);
        if stay_start > now + Duration::days(MAX_AHEAD_DAYS) {
            return Err(ActivityError::Invalid(format!(
                "That is too far ahead; plan at most {MAX_AHEAD_DAYS} days ahead."
            )));
        }
        let life = self.life();
        let mut notes = Vec::new();
        let (place, target) = match input.place.as_deref().filter(|p| !placeholder(p)) {
            Some(p) => {
                let who = self.asker_for(&input.decided_by).await;
                let (pl, target) = self.activity_place(p, input.geocode, &who).await;
                (Some(pl), target)
            }
            None => (None, None),
        };
        let mut there = None;
        let mut back = None;
        if let Some(pl) = &place
            && !pl.home
        {
            match (&target, self.role_place(PlaceRole::Home)) {
                (Some(to), Some(home)) => {
                    let guess = stay_start - Duration::minutes(20);
                    let from = self.start_place(&life, guess).unwrap_or(home.clone());
                    there = self.leg(&from, to, guess.max(now), &pl.name).await;
                    let stay_end = stay_start + Duration::minutes(minutes as i64);
                    back = if from.id == home.id {
                        there.clone().map(|l| Leg {
                            to: "home".into(),
                            ..l
                        })
                    } else {
                        self.leg(to, &home, stay_end, "home").await
                    };
                    if there.is_none() {
                        notes.push(format!(
                            "{} cannot be reached from {}, so no trip was added.",
                            pl.name, from.name
                        ));
                    }
                }
                (None, _) => notes.push(format!(
                    "You do not know where {} is, so no trip there was added; add the way there as a part if it takes time.",
                    pl.name
                )),
                (Some(_), None) => notes.push(
                    "Your home is not set, so no trip there was added.".to_string(),
                ),
            }
        }
        let mut steps = input.steps.clone();
        if there.is_some() {
            steps.retain(|(t, _)| !is_trip(t));
        }
        let mut draft = Draft {
            title: title.clone(),
            kind: input.kind,
            stay_start,
            stay_minutes: minutes,
            parts: steps.into_iter().take(MAX_STEPS).collect(),
            there,
            back,
        };
        let (start, _, _) = draft.layout();
        if start < now {
            // She should have left already: she gets there late.
            let late = now - start;
            draft.stay_start += late;
            if input.at.is_some() && late >= Duration::minutes(2) {
                notes.push(format!(
                    "You would have had to leave already, so you get there around {}.",
                    hm(draft.stay_start, tz)
                ));
            }
        }
        if let Some((w0, w1)) = within {
            fit_into(&mut draft, w0.max(now), w1)?;
        }
        let (start, end, steps) = draft.layout();
        let with = self.companions(&input.with).await;
        let mut a = PlannedActivity {
            id: ActivityId::new(),
            title,
            kind: input.kind,
            start,
            end,
            status: ActivityStatus::Planned,
            steps,
            place,
            with,
            decided_by: input.decided_by,
            created_at: now,
            updated_at: now,
            moved_from: None,
            ended_early: false,
        };
        a.status = a.status_at(now);
        // One thing at a time: starting something new now ends what runs.
        let mut stopped = None;
        for other in self
            .activity_list()
            .iter()
            .filter(|o| o.counts() && o.end > now)
        {
            if !other.overlaps(a.start, a.end) {
                continue;
            }
            if input.at.is_none() && other.contains(now) && stopped.is_none() {
                stopped = Some(other.clone());
                continue;
            }
            return Err(ActivityError::Conflict(Box::new(other.clone())));
        }
        if let Some(mut old) = stopped {
            old.stop(now);
            old.status = ActivityStatus::Done;
            old.updated_at = now;
            self.store_activity(&old).await.map_err(internal)?;
            notes.push(format!("You stopped {}.", old.summary()));
            self.activity_event(&old, "ended");
        }
        for b in life
            .base_plan(stay_start.with_timezone(&tz).date_naive())
            .blocks
        {
            if matches!(b.activity, Activity::Work | Activity::Study)
                && b.start < a.end
                && a.start < b.end
                && !matches!(a.kind, Activity::Work | Activity::Study)
            {
                notes.push(format!(
                    "It falls in {} ({} to {}), which it replaces.",
                    b.label,
                    hm(b.start, tz),
                    hm(b.end, tz)
                ));
                break;
            }
        }
        self.store_activity(&a).await.map_err(internal)?;
        self.activities_changed(
            &a,
            if a.status == ActivityStatus::Running {
                "started"
            } else {
                "planned"
            },
        )
        .await;
        tracing::info!(activity = %a.id, title = %a.title, start = %a.start, end = %a.end, "activity planned");
        Ok((a, notes))
    }

    async fn companions(&self, ids: &[ContactId]) -> Vec<Companion> {
        let ids = ids.to_vec();
        let people = self
            .inner
            .db
            .call(move |c| {
                let mut out = Vec::new();
                for id in ids {
                    if let Some(k) = oshi_store::contacts::get(c, &id)? {
                        out.push(k);
                    }
                }
                Ok(out)
            })
            .await
            .unwrap_or_default();
        let mut out: Vec<Companion> = Vec::new();
        for k in people {
            if !out.iter().any(|c| c.contact_id == k.id) {
                out.push(Companion {
                    contact_id: k.id,
                    user_id: k.user_id,
                    name: clean_name(&k.name),
                });
            }
        }
        out
    }

    pub(crate) async fn store_activity(&self, a: &PlannedActivity) -> Result<()> {
        let row = to_row(a);
        self.inner.db.call(move |c| store::save(c, &row)).await
    }

    /// After a change: reload her day, tell admins, move her in novel mode
    /// and shorten availability windows her day no longer leaves room for.
    async fn activities_changed(&self, a: &PlannedActivity, change: &str) {
        if let Err(e) = self.load_activities().await {
            tracing::warn!(error = %e, "could not reload activities");
        }
        if let Ok(mut seen) = self.inner.activities.seen.lock() {
            let now = self.now();
            seen.insert(
                a.id,
                (a.status_at(now), a.part_at(now).and_then(|p| p.step)),
            );
        }
        self.activity_event(a, change);
        self.recut_windows().await;
        if let Err(e) = self.novel_sync().await {
            tracing::warn!(error = %e, "novel sync failed");
        }
        self.inner.scheduler.wake();
    }

    pub(crate) fn activity_event(&self, a: &PlannedActivity, change: &str) {
        if let Some(d) = self.inner.debug.log.when_on() {
            // How the change sits on her day: the blocks it takes over.
            let life = self.life();
            let day = a.start.with_timezone(&life.timezone()).date_naive();
            let overlay: Vec<_> = life
                .day_plan(day)
                .blocks
                .into_iter()
                .filter(|b| b.planned.as_ref().is_some_and(|p| p.id == a.id))
                .collect();
            d.record(
                oshi_core::debug::kind::ACTIVITY,
                a.with.iter().find_map(|c| c.user_id),
                None,
                format!(
                    "activity {change}: {} ({})",
                    a.title,
                    a.status_at(self.now()).as_str()
                ),
                serde_json::json!({ "change": change, "activity": a, "overlay": overlay }),
            );
        }
        self.inner.bus.publish(
            Audience::Admin,
            EngineEvent::ActivityChanged {
                id: a.id,
                change: change.into(),
                title: a.title.clone(),
                status: a.status_at(self.now()).as_str().into(),
            },
        );
    }

    /// Changes, moves, shortens or cancels an activity or one of its parts.
    pub async fn change_activity(
        &self,
        id: ActivityId,
        change: ActivityChange,
    ) -> std::result::Result<(PlannedActivity, String), ActivityError> {
        let _one = self.inner.activities.write.lock().await;
        // Whole seconds, as the database keeps them.
        let now = self.now().trunc_subsecs(0);
        let tz = self.config().character.tz();
        let mut a = self
            .activity(id)
            .await
            .map_err(internal)?
            .ok_or(ActivityError::NotFound)?;
        if !a.counts() || a.end <= now {
            return Err(ActivityError::Over);
        }
        let running = a.start <= now;
        if change.step.is_some_and(|i| i >= a.steps.len()) {
            return Err(ActivityError::Invalid(format!(
                "It has {} parts; there is no part {}.",
                a.steps.len(),
                change.step.unwrap_or_default() + 1
            )));
        }
        let what;
        let event;
        if change.cancel {
            match change.step {
                Some(i) => {
                    let label = a.steps.get(i).map(|s| s.title.clone()).unwrap_or_default();
                    if !a.remove_step(i, now) {
                        return Err(ActivityError::Invalid("That part is already over.".into()));
                    }
                    what = format!("Skipped {label} in {}.", a.summary());
                    event = "changed";
                }
                None if running => {
                    a.stop(now);
                    a.status = ActivityStatus::Done;
                    what = format!("Stopped {} at {}.", a.summary(), hm(now, tz));
                    event = "ended";
                }
                None => {
                    a.status = ActivityStatus::Cancelled;
                    what = format!("Cancelled {}.", a.summary());
                    event = "cancelled";
                }
            }
        } else {
            let mut parts = Vec::new();
            if let Some(t) = change
                .title
                .as_deref()
                .map(clean_title)
                .filter(|t| !t.is_empty())
            {
                a.title = t;
                parts.push(format!("now called {}", a.title));
            }
            if let Some(at) = change.at.map(|t| t.trunc_subsecs(0)) {
                if change.step.is_some() {
                    return Err(ActivityError::Invalid(
                        "Move the whole activity, not one part.".into(),
                    ));
                }
                if running {
                    return Err(ActivityError::Invalid(
                        "It has already started; change how long it takes or stop it.".into(),
                    ));
                }
                if at > now + Duration::days(MAX_AHEAD_DAYS) {
                    return Err(ActivityError::Invalid(format!(
                        "That is too far ahead; plan at most {MAX_AHEAD_DAYS} days ahead."
                    )));
                }
                let (stay, _) = a.stay();
                let mut delta = at - stay;
                if a.start + delta < now {
                    delta = now - a.start;
                }
                if delta != Duration::zero() {
                    a.moved_from = a.moved_from.or(Some(stay));
                    a.shift(delta);
                    let (stay, _) = a.stay();
                    let leave = a
                        .leg_there()
                        .map(|l| format!(" (you leave at {})", hm(l.start, tz)))
                        .unwrap_or_default();
                    parts.push(format!(
                        "moved to {} {}{leave}",
                        day_word(stay, now, tz),
                        hm(stay, tz)
                    ));
                }
            }
            if let Some(m) = change.minutes {
                let m = m.clamp(1, MAX_MINUTES);
                match change.step {
                    Some(i) => {
                        let label = a.steps.get(i).map(|s| s.title.clone()).unwrap_or_default();
                        if !a.set_step_minutes(i, m, now) {
                            return Err(ActivityError::Invalid(
                                "That part is already over.".into(),
                            ));
                        }
                        parts.push(format!("{label} takes {m} minutes"));
                    }
                    None => {
                        if !a.set_stay_minutes(m, now) {
                            return Err(ActivityError::Invalid(
                                "You are already on the way back.".into(),
                            ));
                        }
                        parts.push(format!("{m} minutes there"));
                    }
                }
            }
            if parts.is_empty() {
                return Err(ActivityError::Invalid(
                    "Say what changes: the time, how long, the title, or cancel it.".into(),
                ));
            }
            what = format!(
                "Changed {}: {}. It now runs {} {} to {}.",
                a.summary(),
                parts.join(", "),
                day_word(a.start, now, tz),
                hm(a.start, tz),
                hm(a.end, tz)
            );
            event = "changed";
        }
        if a.counts() {
            if let Some(other) = self
                .activity_list()
                .iter()
                .find(|o| o.id != a.id && o.counts() && o.end > now && o.overlaps(a.start, a.end))
            {
                return Err(ActivityError::Conflict(Box::new(other.clone())));
            }
            a.status = a.status_at(now);
        }
        a.updated_at = now;
        self.store_activity(&a).await.map_err(internal)?;
        self.activities_changed(&a, event).await;
        tracing::info!(activity = %a.id, change = event, "activity changed");
        Ok((a, what))
    }

    /// Ends open availability windows where her day now leaves no room.
    async fn recut_windows(&self) {
        let now = self.now();
        let life = self.life();
        let open: Vec<(oshi_core::platform::Platform, crate::window::Window)> = self
            .inner
            .presence
            .lock()
            .map(|m| {
                m.iter()
                    .filter_map(|(p, t)| {
                        t.window
                            .clone()
                            .filter(|w| w.until > now)
                            .map(|w| (p.clone(), w))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut changed = false;
        for (p, w) in open {
            if let Some((until, reason)) = life.recut_window(now, w.until)
                && until < w.until
                && let Ok(mut m) = self.inner.presence.lock()
                && let Some(t) = m.get_mut(&p)
                && let Some(win) = t.window.as_mut()
            {
                win.until = until.max(now);
                win.reason = reason;
                changed = true;
            }
        }
        if changed {
            self.save_windows().await;
        }
    }

    // ---- the life tick ------------------------------------------------------

    /// Moves activities from planned to running to done, with an event at
    /// each change and each new part.
    pub(crate) async fn activity_tick(&self, now: DateTime<Utc>) {
        let list = self.activity_list();
        let mut events = Vec::new();
        let mut stored = Vec::new();
        if let Ok(mut seen) = self.inner.activities.seen.lock() {
            for a in list.iter().filter(|a| a.counts()) {
                let status = a.status_at(now);
                let part = (status == ActivityStatus::Running)
                    .then(|| a.part_at(now).map(|p| p.step))
                    .flatten()
                    .flatten();
                if status != a.status {
                    let mut x = a.clone();
                    x.status = status;
                    stored.push(x);
                }
                match seen.insert(a.id, (status, part)) {
                    // First look after a start: no events for the past.
                    None => {}
                    Some((s, _)) if s != status => events.push((
                        a.clone(),
                        match status {
                            ActivityStatus::Running => "started",
                            _ => "ended",
                        },
                    )),
                    Some((_, p)) if p != part && status == ActivityStatus::Running => {
                        events.push((a.clone(), "step"))
                    }
                    _ => {}
                }
            }
        }
        for a in &stored {
            if let Err(e) = self.store_activity(a).await {
                tracing::warn!(error = %e, "could not save an activity");
            }
        }
        if !stored.is_empty()
            && let Err(e) = self.load_activities().await
        {
            tracing::warn!(error = %e, "could not reload activities");
        }
        for (a, change) in events {
            tracing::debug!(activity = %a.id, change, "activity moved on");
            self.activity_event(&a, change);
        }
    }

    /// Forgets activities that ended more than `life.activity_history_days` ago.
    pub(crate) async fn prune_activities(&self, now: DateTime<Utc>) -> Result<usize> {
        let days = self.config().life.activity_history_days;
        if days == 0 {
            return Ok(0);
        }
        let before = now - Duration::days(days as i64);
        self.inner.db.call(move |c| store::prune(c, before)).await
    }

    // ---- history ------------------------------------------------------------

    /// Her day on `date`: the plan blocks with her activities in their
    /// place, and activities that were called off.
    pub async fn day_history(&self, date: NaiveDate) -> Result<Vec<HistoryEntry>> {
        let today = self
            .now()
            .with_timezone(&self.config().character.tz())
            .date_naive();
        if (date - today).num_days().abs() > 3660 {
            return Err(Error::invalid("pick a day within ten years of today"));
        }
        let base = self.life();
        let plan0 = base.base_plan(date);
        let (Some(d0), Some(d1)) = (plan0.start(), plan0.end()) else {
            return Ok(Vec::new());
        };
        let acts = self.activities_between(d0, d1).await?;
        let life = base.with_activities(Arc::new(acts.clone()));
        let plan = life.day_plan(date);
        let mut out = Vec::new();
        let mut done: Vec<ActivityId> = Vec::new();
        for b in plan.blocks {
            match &b.planned {
                Some(r) => {
                    if done.contains(&r.id) {
                        continue;
                    }
                    done.push(r.id);
                    if let Some(a) = acts.iter().find(|a| a.id == r.id) {
                        out.push(HistoryEntry {
                            start: a.start,
                            end: a.end,
                            source: "activity",
                            kind: a.kind,
                            label: a.summary(),
                            activity: Some(self.activity_view(a)),
                        });
                    }
                }
                None => out.push(HistoryEntry {
                    start: b.start,
                    end: b.end,
                    source: "plan",
                    kind: b.activity,
                    label: b.label,
                    activity: None,
                }),
            }
        }
        for a in acts.iter().filter(|a| !a.counts()) {
            out.push(HistoryEntry {
                start: a.start,
                end: a.end,
                source: "activity",
                kind: a.kind,
                label: a.summary(),
                activity: Some(self.activity_view(a)),
            });
        }
        out.sort_by_key(|e| e.start);
        Ok(out)
    }

    // ---- her tools ------------------------------------------------------------

    /// Her activity tools in a chat: planning and changing in private chats
    /// with someone who has `activities` on, looking back anywhere it is on.
    pub(crate) fn activity_tools(
        &self,
        chat: &Chat,
        enabled: &dyn Fn(&str) -> bool,
    ) -> Vec<ToolSpec> {
        if !enabled(feature::ACTIVITIES) {
            return Vec::new();
        }
        let mut out = Vec::new();
        if chat.kind == ChatKind::Private && chat.user_id.is_some() {
            out.push(self.start_activity_tool());
            out.push(change_activity_tool());
        }
        out.push(activity_history_tool());
        out
    }

    fn start_activity_tool(&self) -> ToolSpec {
        let kinds: Vec<&str> = TOOL_KINDS.iter().map(|(k, _)| k.as_str()).collect();
        let lengths = TOOL_KINDS
            .iter()
            .map(|(k, m)| format!("{} {m}", k.as_str()))
            .collect::<Vec<_>>()
            .join(", ");
        let places: Vec<String> = self
            .places()
            .into_iter()
            .filter(|p| p.contact.is_none())
            .take(10)
            .map(|p| match p.role {
                Some(PlaceRole::Home) => "home".to_string(),
                Some(PlaceRole::Work) => format!("work ({})", p.name),
                None => p.name,
            })
            .chain(
                self.scenes()
                    .into_iter()
                    .filter(|s| s.place.is_none() && s.kind != crate::scenes::SceneKind::HerHome)
                    .take(5)
                    .map(|s| s.name),
            )
            .collect();
        let places = if places.is_empty() {
            String::new()
        } else {
            format!(" Places you know: {}.", places.join("; "))
        };
        ToolSpec {
            name: START_ACTIVITY.into(),
            description: format!(
                "Call this when you decide to do something, or agree on a plan with the person you are talking with: a film tonight, a run now, sushi at 8. It goes in your day, and the way there and back is added for a place you know. Set minutes to how long it takes once you are there. Typical minutes: {lengths}.{places}"
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": {"type": "string", "description": "What you will do, in a few words", "examples": ["sushi at Sushi Ko"]},
                    "kind": {"type": "string", "enum": kinds, "examples": ["meal"]},
                    "minutes": {"type": "integer", "description": "How long it takes once you are there", "examples": [60]},
                    "at": {"type": "string", "description": "When it starts: now, or the time you agreed on, like 20:00 or tomorrow 18:30", "examples": ["20:00"]},
                    "place": {"type": "string", "description": "Where, when it is not at home"},
                    "with": {"type": "string", "description": "\"you\" when the person you are talking with joins, and the names of others who come"},
                    "steps": {"type": "string", "description": "Parts in order with minutes, like: choosing from the menu 5; eating 60. Leave out the way there and back"}
                },
                "required": ["title", "kind", "minutes", "at"]
            }),
            owner: ToolOwner::Engine,
            feature: Some(feature::ACTIVITIES.into()),
        }
    }

    /// Runs one of her activity tools. Returns what she reads and, when she
    /// started something that takes her away from the chat now, why.
    pub(crate) async fn activity_call(
        &self,
        name: &str,
        chat: &Chat,
        user: Option<&User>,
        args: &serde_json::Value,
    ) -> (String, Option<String>) {
        let s = |k: &str| {
            args.get(k)
                .and_then(|v| match v {
                    serde_json::Value::String(s) => Some(s.trim().to_string()),
                    serde_json::Value::Number(n) => Some(n.to_string()),
                    serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
                        Some(v.to_string())
                    }
                    _ => None,
                })
                .filter(|v| !placeholder(v))
        };
        tracing::debug!(tool = name, args = %args, "activity tool");
        let tz = self.config().character.tz();
        let now = self.now();
        match name {
            ACTIVITY_HISTORY => {
                let date = s("date")
                    .and_then(|d| parse_day(&d, now, tz))
                    .unwrap_or_else(|| now.with_timezone(&tz).date_naive());
                (self.history_text(date).await, None)
            }
            START_ACTIVITY => {
                let Some(title) = s("title") else {
                    return ("Say what you will do.".into(), None);
                };
                let kind = s("kind")
                    .and_then(|k| parse_kind(&k))
                    .unwrap_or(Activity::Free);
                let minutes = args
                    .get("minutes")
                    .and_then(|v| {
                        v.as_u64()
                            .or_else(|| v.as_str().and_then(|x| x.trim().parse().ok()))
                    })
                    .filter(|m| *m > 1)
                    .map(|m| m as u32)
                    .unwrap_or_else(|| typical_minutes(kind));
                let at = match s("at")
                    .filter(|a| !matches!(a.to_lowercase().as_str(), "now" | "right now" | "today"))
                {
                    Some(a) => match parse_when(&a, now, tz) {
                        Some(t) => Some(t),
                        None => {
                            return (
                                format!(
                                    "\"{a}\" is not a time that is still to come. Say it like 20:00 or tomorrow 18:30."
                                ),
                                None,
                            );
                        }
                    },
                    None => None,
                };
                let with = self.with_from(s("with").as_deref(), user).await;
                let steps = s("steps").map(|t| parse_steps(&t)).unwrap_or_default();
                let geocode = user.is_some_and(|u| self.feature_enabled(u, feature::TRAVEL));
                let input = ActivityInput {
                    title,
                    kind,
                    minutes,
                    at,
                    place: s("place"),
                    with,
                    steps,
                    decided_by: DecidedBy {
                        by: Decider::Her,
                        user_id: user.map(|u| u.id),
                        chat_id: Some(chat.id),
                        platform: Some(chat.platform.to_string()),
                    },
                    geocode,
                };
                match self.plan_activity(input).await {
                    Ok((a, notes)) => {
                        self.mark_tool_change(chat.id);
                        let mut text = self.planned_text(&a, now);
                        for n in notes {
                            text.push(' ');
                            text.push_str(&n);
                        }
                        text.push_str(" Say it in your own words.");
                        (text, self.leaving_for(&a))
                    }
                    Err(e) => (self.error_text(e, now), None),
                }
            }
            CHANGE_ACTIVITY => {
                let list = self.activity_list();
                let target = s("activity").unwrap_or_default();
                let a = match find_activity(&list, &target, now, tz) {
                    Ok(a) => a.clone(),
                    Err(e) => return (format!("{e} {}", self.plans_hint(now)), None),
                };
                if let Some(u) = user {
                    let others: Vec<&str> = a
                        .with
                        .iter()
                        // People who are not users cannot change it with her.
                        .filter(|c| c.user_id.is_some() && c.user_id != Some(u.id))
                        .map(|c| c.name.as_str())
                        .collect();
                    if !others.is_empty() {
                        return (
                            format!(
                                "You planned {} with {}; that is for them to change with you, not here.",
                                a.title,
                                others.join(" and ")
                            ),
                            None,
                        );
                    }
                }
                let step = match s("step") {
                    Some(st) => match find_step(&a, &st) {
                        Some(i) => Some(i),
                        None => {
                            let names: Vec<&str> =
                                a.steps.iter().map(|s| s.title.as_str()).collect();
                            return (
                                format!(
                                    "{} has no part like \"{st}\". Its parts: {}.",
                                    a.title,
                                    names.join(", ")
                                ),
                                None,
                            );
                        }
                    },
                    None => None,
                };
                let at = match s("at") {
                    Some(t) => match parse_when(&t, now, tz) {
                        Some(x) => Some(x),
                        None => {
                            return (
                                format!(
                                    "\"{t}\" is not a time that is still to come. Say it like 21:00."
                                ),
                                None,
                            );
                        }
                    },
                    None => None,
                };
                let change = ActivityChange {
                    title: s("title"),
                    at,
                    minutes: args
                        .get("minutes")
                        .and_then(|v| {
                            v.as_u64()
                                .or_else(|| v.as_str().and_then(|x| x.trim().parse().ok()))
                        })
                        .filter(|m| *m > 0)
                        .map(|m| m as u32),
                    step,
                    cancel: args
                        .get("cancel")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                };
                match self.change_activity(a.id, change).await {
                    Ok((a, what)) => {
                        self.mark_tool_change(chat.id);
                        let leaving = self.leaving_for(&a);
                        (format!("{what} Say it in your own words."), leaving)
                    }
                    Err(e) => (self.error_text(e, now), None),
                }
            }
            _ => (format!("There is no tool called `{name}`."), None),
        }
    }

    fn mark_tool_change(&self, chat: ChatId) {
        if let Ok(mut m) = self.inner.activities.by_tool.lock() {
            m.insert(chat, self.now());
        }
    }

    /// Why she has to put the phone down now, when `a` runs and its part
    /// now leaves no room for chatting.
    fn leaving_for(&self, a: &PlannedActivity) -> Option<String> {
        let now = self.now();
        let b = self.life().block_at(now);
        let ours = b.planned.as_ref().is_some_and(|r| r.id == a.id);
        (ours && a.counts() && b.availability < LEAVE_BELOW)
            .then(|| format!("busy with {}", a.title))
    }

    /// People `with` names: "you" and the like for the person she talks
    /// with, otherwise people she knows by name or another name she uses,
    /// among the contacts this person may hear about.
    async fn with_from(&self, text: Option<&str>, user: Option<&User>) -> Vec<ContactId> {
        let Some(text) = text else {
            return Vec::new();
        };
        let words = fold_words(text);
        let mut out: Vec<ContactId> = Vec::new();
        let me = ["you", "us", "we", "together", "both", "me", "user"];
        if let Some(u) = user
            && words.iter().any(|w| me.contains(&w.as_str()))
        {
            out.push(u.id.into());
        }
        for k in self.contacts_known_to(user).await {
            let named = k.names().any(|n| {
                let n = fold_words(n);
                !n.is_empty() && n.iter().all(|w| words.contains(w))
            });
            if named && !out.contains(&k.id) {
                out.push(k.id);
            }
        }
        out
    }

    fn planned_text(&self, a: &PlannedActivity, now: DateTime<Utc>) -> String {
        let tz = self.config().character.tz();
        let (stay, stay_end) = a.stay();
        let at = a
            .place
            .as_ref()
            .filter(|p| !p.home)
            .map(|p| format!(" at {}", p.name))
            .unwrap_or_default();
        let mut text = if a.start <= now {
            format!("Started: {}{at}, until {}.", a.summary(), hm(a.end, tz))
        } else {
            format!(
                "Planned: {}{at}, {} {} to {}.",
                a.summary(),
                day_word(stay, now, tz),
                hm(stay, tz),
                hm(stay_end, tz)
            )
        };
        if let Some(l) = a.leg_there() {
            text.push_str(&format!(
                " You leave at {} ({}, {} min)",
                hm(l.start, tz),
                l.title,
                l.minutes()
            ));
            match a.leg_back() {
                Some(b) => text.push_str(&format!(" and are back home around {}.", hm(b.end, tz))),
                None => text.push('.'),
            }
        }
        let parts: Vec<String> = a
            .parts()
            .iter()
            .filter(|p| {
                p.step
                    .and_then(|i| a.steps.get(i))
                    .is_none_or(|s| s.travel.is_none())
            })
            .map(|p| format!("{} {}", a.part_label(p), hm(p.start, tz)))
            .collect();
        if parts.len() > 1 {
            text.push_str(&format!(" Parts: {}.", parts.join(", ")));
        }
        text
    }

    fn error_text(&self, e: ActivityError, now: DateTime<Utc>) -> String {
        let tz = self.config().character.tz();
        match e {
            ActivityError::Invalid(m) => m,
            ActivityError::NotFound => {
                format!("There is no such activity. {}", self.plans_hint(now))
            }
            ActivityError::Over => "That one is over or was called off.".into(),
            ActivityError::Conflict(o) => format!(
                "That overlaps {} ({} {} to {}). Move or cancel that one with change_activity first, or pick another time.",
                o.summary(),
                day_word(o.start, now, tz),
                hm(o.start, tz),
                hm(o.end, tz)
            ),
        }
    }

    fn plans_hint(&self, now: DateTime<Utc>) -> String {
        let life = self.life();
        let mut names: Vec<String> = Vec::new();
        if let Some(a) = life.activity_at(now) {
            names.push(format!("{} (now)", a.title));
        }
        let tz = self.config().character.tz();
        for a in life
            .upcoming(now, now + Duration::days(MAX_AHEAD_DAYS))
            .into_iter()
            .take(5)
        {
            names.push(format!(
                "{} ({} {})",
                a.title,
                day_word(a.start, now, tz),
                hm(a.stay().0, tz)
            ));
        }
        if names.is_empty() {
            "You have nothing planned.".into()
        } else {
            format!("Your activities: {}.", names.join("; "))
        }
    }

    /// What she reads from `activity_history`.
    pub(crate) async fn history_text(&self, date: NaiveDate) -> String {
        let now = self.now();
        let tz = self.config().character.tz();
        let today = now.with_timezone(&tz).date_naive();
        let entries = match self.day_history(date).await {
            Ok(e) => e,
            Err(_) => return "You cannot remember your day right now.".into(),
        };
        let day = date.format("%A %-d %B").to_string();
        if date > today {
            let lines: Vec<String> = entries
                .iter()
                .filter(|e| e.source == "activity")
                .filter_map(|e| e.activity.as_ref())
                .filter(|v| v.activity.counts())
                .map(|v| {
                    format!(
                        "- {} to {}: {}",
                        hm(v.activity.stay().0, tz),
                        hm(v.activity.end, tz),
                        v.summary
                    )
                })
                .collect();
            return if lines.is_empty() {
                format!("{day} has not come yet, and you have nothing planned for it.")
            } else {
                format!(
                    "{day} has not come yet. Your plans then:\n{}",
                    lines.join("\n")
                )
            };
        }
        let mut lines = Vec::new();
        for e in entries.iter().filter(|e| e.start <= now) {
            let end = if e.end > now {
                "now".to_string()
            } else {
                hm(e.end, tz)
            };
            match &e.activity {
                Some(v) if !v.activity.counts() => lines.push(format!(
                    "- {}: {} (called off)",
                    hm(v.activity.stay().0, tz),
                    v.summary
                )),
                Some(v) => {
                    let parts: Vec<String> = v
                        .parts
                        .iter()
                        .filter(|p| p.start <= now)
                        .map(|p| p.label.clone())
                        .collect();
                    lines.push(format!(
                        "- {} to {end}: {}{}",
                        hm(e.start, tz),
                        v.summary,
                        if parts.len() > 1 {
                            format!(" ({})", parts.join(", "))
                        } else {
                            String::new()
                        }
                    ));
                }
                None => lines.push(format!("- {} to {end}: {}", hm(e.start, tz), e.label)),
            }
        }
        if lines.is_empty() {
            return format!("Nothing to remember on {day}.");
        }
        let upto = if date == today {
            format!(", up to {}", hm(now, tz))
        } else {
            String::new()
        };
        format!("Your day on {day}{upto}:\n{}", lines.join("\n"))
    }

    // ---- caught after the reply ---------------------------------------------

    /// The appraisal found a plan she agreed to without calling the tool.
    /// It is kept only when a word of its title is in what was said, its
    /// time, when it has one, was said too, and she did not plan or change
    /// anything in that chat since the words were said.
    pub(crate) async fn activity_from_appraisal(
        &self,
        user: UserId,
        chat_id: oshi_core::ids::ChatId,
        said_at: DateTime<Utc>,
        said: &str,
        v: &serde_json::Value,
    ) {
        let Some(plan) = v.get("plan").filter(|p| p.is_object()) else {
            return;
        };
        tracing::debug!(%plan, "plan from the appraisal");
        let text = |k: &str| {
            plan.get(k)
                .and_then(|x| match x {
                    serde_json::Value::String(s) => Some(s.trim().to_string()),
                    serde_json::Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .filter(|s| !placeholder(s))
                .unwrap_or_default()
        };
        let title = text("title");
        let said_words: Vec<String> = fold_words(said)
            .into_iter()
            .filter(|w| w.len() >= 3)
            .collect();
        if title.is_empty() {
            return;
        }
        // A title nobody said can only name a plan she already has.
        let title_said = fold_words(&title)
            .iter()
            .any(|w| w.len() >= 3 && said_words.contains(w));
        let now = self.now();
        let tz = self.config().character.tz();
        let at_text = text("at");
        let at = if at_text.is_empty()
            || matches!(at_text.to_lowercase().as_str(), "now" | "right now")
        {
            None
        } else {
            let Some(at) = parse_when(&at_text, now, tz) else {
                return;
            };
            // The hour has to be in the words, in one form or another.
            let local = at.with_timezone(&tz);
            let h24 = local.format("%-H").to_string();
            let h12 = local.format("%-I").to_string();
            let nums: Vec<String> = said
                .split(|c: char| !c.is_ascii_digit())
                .filter(|n| !n.is_empty())
                .map(|n| n.trim_start_matches('0').to_string())
                .collect();
            if !nums.iter().any(|n| *n == h24 || *n == h12) {
                return;
            }
            Some(at)
        };
        // Her tools already did it in this chat.
        let touched = self
            .inner
            .activities
            .by_tool
            .lock()
            .ok()
            .and_then(|m| m.get(&chat_id).copied())
            .is_some_and(|t| t >= said_at);
        if touched {
            return;
        }
        // The same plan at another time: it moved.
        let words: Vec<String> = fold_words(&title)
            .into_iter()
            .filter(|w| w.len() >= 3)
            .collect();
        let caught_kind = parse_kind(&text("kind"));
        let same = self
            .activity_list()
            .iter()
            .find(|a| {
                a.counts()
                    && a.start > now
                    && (a.decided_by.chat_id == Some(chat_id)
                        || a.with.iter().any(|c| c.user_id == Some(user)))
                    && (fold_words(&a.title).iter().any(|w| words.contains(w))
                        || (!title_said && caught_kind == Some(a.kind)))
            })
            .cloned();
        if let Some(a) = same {
            let Some(at) = at else {
                return;
            };
            if (at - a.stay().0).num_minutes().abs() < 5 {
                return;
            }
            let change = ActivityChange {
                at: Some(at),
                ..Default::default()
            };
            match self.change_activity(a.id, change).await {
                Ok((a, _)) => {
                    tracing::info!(activity = %a.id, title = %a.title, "caught a moved plan after the reply")
                }
                Err(e) => tracing::debug!(?e, "a moved plan from the appraisal was not kept"),
            }
            return;
        }
        if !title_said {
            return;
        }
        let kind = caught_kind.unwrap_or(Activity::Free);
        let minutes = text("minutes")
            .parse::<u32>()
            .ok()
            .filter(|m| *m > 1)
            .unwrap_or_else(|| typical_minutes(kind));
        let joins = plan
            .get("with_user")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        let chat = crate::turn::load_chat(self, chat_id).await.ok();
        let input = ActivityInput {
            title,
            kind,
            minutes,
            at,
            place: Some(text("place")).filter(|p| !p.is_empty()),
            with: if joins { vec![user.into()] } else { Vec::new() },
            steps: Vec::new(),
            decided_by: DecidedBy {
                by: Decider::Caught,
                user_id: Some(user),
                chat_id: Some(chat_id),
                platform: chat.map(|c| c.platform.to_string()),
            },
            geocode: false,
        };
        match self.plan_activity(input).await {
            Ok((a, _)) => {
                tracing::info!(activity = %a.id, title = %a.title, "caught a plan after the reply")
            }
            Err(e) => tracing::debug!(?e, "a plan from the appraisal was not kept"),
        }
    }
}

/// Moves a draft so it starts and ends inside `w0..w1`, earlier first and
/// then shorter, down to 30 minutes there.
fn fit_into(
    d: &mut Draft,
    w0: DateTime<Utc>,
    w1: DateTime<Utc>,
) -> std::result::Result<(), ActivityError> {
    let too_short = || ActivityError::Invalid("It does not fit in that free time.".into());
    if w1 <= w0 {
        return Err(too_short());
    }
    let (s, _, _) = d.layout();
    if s < w0 {
        d.stay_start += w0 - s;
    }
    let (s, e, _) = d.layout();
    if e > w1 {
        d.stay_start -= (e - w1).min(s - w0);
        let (_, e, _) = d.layout();
        if e > w1 {
            let over = ((e - w1).num_seconds() + 59) / 60;
            let left = d.stay_minutes as i64 - over;
            if left < 30 {
                return Err(too_short());
            }
            d.stay_minutes = left as u32;
            d.parts.clear();
        }
    }
    Ok(())
}

fn internal(e: Error) -> ActivityError {
    ActivityError::Invalid(format!("That did not work: {}", e.message))
}

/// Added to the appraisal instructions in private chats where she has the
/// activity tools: the same call catches a plan she agreed to without
/// calling `start_activity`.
pub(crate) const PLAN_RULE: &str = "\n- Also add \"plan\": null, unless in this exchange she firmly decides to do something now, later today or tomorrow, agrees to the user's proposal to do something together (a film tonight, a run now, sushi at 8), or they agree to move one of her plans to another time. Then give {\"title\": \"a few words\", \"kind\": \"meal, social, outing, exercise, hobby, errand, chores, free, work or study\", \"at\": \"HH:MM (the new time when a plan moves), or empty for now\", \"minutes\": a typical length as a number, \"place\": \"where, or empty\", \"with_user\": true when the user joins}. Maybe, thinking of, and a proposal she turns down or leaves open are not plans.";

fn change_activity_tool() -> ToolSpec {
    ToolSpec {
        name: CHANGE_ACTIVITY.into(),
        description: "Change one of your activities when plans change: move it to another time, make it shorter or longer, rename it, or call it off. With step, only that part changes (eating takes longer, skip the menu).".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "activity": {"type": "string", "description": "Which one: current, or a word of its title", "examples": ["sushi"]},
                "step": {"type": "string", "description": "Only this part, by a word of its title"},
                "at": {"type": "string", "description": "New start time, like 21:00", "examples": ["21:00"]},
                "minutes": {"type": "integer", "description": "New length, of the part when step is set"},
                "title": {"type": "string", "description": "New title"},
                "cancel": {"type": "boolean", "description": "true to call it off (a running one stops now)"}
            },
            "required": ["activity"]
        }),
        owner: ToolOwner::Engine,
        feature: Some(feature::ACTIVITIES.into()),
    }
}

fn activity_history_tool() -> ToolSpec {
    ToolSpec {
        name: ACTIVITY_HISTORY.into(),
        description: "Look back at what you did on a day, part by part, or see what you planned for a coming day. Use it when someone asks what you did or are doing.".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "date": {"type": "string", "description": "today, yesterday, a weekday or YYYY-MM-DD", "examples": ["today"]}
            }
        }),
        owner: ToolOwner::Engine,
        feature: Some(feature::ACTIVITIES.into()),
    }
}

/// The activity `text` names among those not over: `current`, a word of
/// the title or place, its time (`20:00`) or its id.
fn find_activity<'a>(
    list: &'a [PlannedActivity],
    text: &str,
    now: DateTime<Utc>,
    tz: chrono_tz::Tz,
) -> std::result::Result<&'a PlannedActivity, String> {
    let open: Vec<&PlannedActivity> = list.iter().filter(|a| a.counts() && a.end > now).collect();
    if open.is_empty() {
        return Err("You have no activity planned or going on.".into());
    }
    let t = text.trim().to_lowercase();
    if let Ok(id) = t.parse::<ActivityId>()
        && let Some(a) = open.iter().find(|a| a.id == id)
    {
        return Ok(a);
    }
    let current = open.iter().find(|a| a.contains(now)).copied();
    let generic = [
        "",
        "current",
        "now",
        "this",
        "it",
        "this one",
        "the current one",
        "current activity",
        "activity",
    ];
    if generic.contains(&t.as_str()) {
        if let Some(a) = current {
            return Ok(a);
        }
        if open.len() == 1 {
            return Ok(open[0]);
        }
        return Err("Say which activity.".into());
    }
    // A time like 20:00 or 8pm.
    if let Some((h, m, pm)) = time_of_day(&t) {
        let hit = open.iter().find(|a| {
            let local = a.stay().0.with_timezone(&tz);
            let lh = local.format("%H").to_string().parse::<u32>().unwrap_or(99);
            let lm = local.format("%M").to_string().parse::<u32>().unwrap_or(99);
            lm == m && (lh == h || (pm.is_none() && lh == h + 12))
        });
        if let Some(a) = hit {
            return Ok(a);
        }
    }
    let stop = [
        "the", "and", "with", "for", "our", "my", "your", "activity", "plan", "plans",
    ];
    let words: Vec<String> = fold_words(&t)
        .into_iter()
        .filter(|w| w.len() >= 3 && !stop.contains(&w.as_str()))
        .collect();
    let best = open
        .iter()
        .map(|a| {
            let mut own = fold_words(&a.title);
            if let Some(p) = &a.place {
                own.extend(fold_words(&p.name));
            }
            let hits = words.iter().filter(|w| own.contains(w)).count();
            (hits, a)
        })
        .filter(|(h, _)| *h > 0)
        .max_by(|x, y| x.0.cmp(&y.0).then(y.1.start.cmp(&x.1.start)));
    match best {
        Some((_, a)) => Ok(a),
        None => Err(format!("You have no activity like \"{text}\".")),
    }
}

/// The part `text` names: a word of its title, or the way there or back.
fn find_step(a: &PlannedActivity, text: &str) -> Option<usize> {
    let w = fold_words(text);
    let has = |x: &str| w.iter().any(|y| y == x);
    let n = a.steps.len();
    if (has("back") || has("home") || has("return")) && a.leg_back().is_some() {
        return Some(n - 1);
    }
    if (has("there") || has("way")) && a.leg_there().is_some() {
        return Some(0);
    }
    if let Ok(i) = text.trim().parse::<usize>()
        && i >= 1
        && i <= n
    {
        return Some(i - 1);
    }
    let words: Vec<&String> = w.iter().filter(|x| x.len() >= 3).collect();
    a.steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let own = fold_words(&s.title);
            (words.iter().filter(|x| own.contains(x)).count(), i)
        })
        .filter(|(h, _)| *h > 0)
        .max_by_key(|(h, i)| (*h, std::cmp::Reverse(*i)))
        .map(|(_, i)| i)
}
