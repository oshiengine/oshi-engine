//! Her own events. Now and then she plans something of her own: karaoke on
//! Saturday, a museum on Sunday, the dentist. `oshi_life::events` decides
//! on which days and finds her free time; here the engine asks the model
//! for the event, keeps it as one of her activities (decided by `event`)
//! with a row in `life_events`, sends invites as messages she writes
//! first, takes the answers, and has her talk about it before and after.
//!
//! Nothing here reaches memory. What happened at an event is kept on the
//! event and shown in her prompt for a few days. It becomes a memory only
//! when she tells someone about it, like anything else she says.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use chrono::{DateTime, Duration, NaiveDate, SubsecRound, Utc};
use oshi_core::ids::{ActivityId, ChatId, ContactId, UserId};
use oshi_core::platform::ChatKind;
use oshi_core::rng::SplitMix64;
use oshi_core::text::{clean_name, fold_words, truncate_chars};
use oshi_core::tool::{ToolOwner, ToolSpec};
use oshi_core::user::{User, UserRole};
use oshi_core::{Error, Result, feature};
use oshi_life::{
    Companion, DecidedBy, Decider, EventKind, EventLoad, EventRoll, FreeSlot, InitiativeReason,
    LifeSim, PlannedActivity,
};
use oshi_store::chats::Chat;
use oshi_store::contacts::Contact;
use oshi_store::life_events::{self as store, GuestRow, LifeEventRow};
use oshi_store::{settings, users};
use oshi_travel::PlaceRole;
use oshi_watcher::{Incident, IncidentKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Engine;
use crate::activities::{
    ActivityChange, ActivityInput, ActivityView, MAX_MINUTES, clean_title, day_word, hm, local_at,
    placeholder, time_of_day,
};
use crate::contacts::{Asker, Reach, reach};
use crate::life::{busy_users, her_day, initiative_context, may_write_first, queue_initiative};
use crate::prompt::human_gap;
use crate::scheduler::Job;

pub const ANSWER_INVITE: &str = "answer_invite";

/// Settings key of the last roll she made.
const ROLL_KEY: &str = "life.events.roll";
/// Free times offered to the model at most.
const MAX_SLOTS: usize = 8;
/// People offered to the model at most.
const MAX_PEOPLE: usize = 12;
/// Guests of one event at most.
const MAX_GUESTS: usize = 5;
/// The shortest free time offered, in minutes.
const MIN_SLOT: i64 = 60;
/// An event starts this long after she plans it at the earliest.
const LEAD_HOURS: i64 = 3;
/// How far ahead she plans.
const AHEAD_DAYS: i64 = 7;
/// What happened stays in her prompt this long.
const OUTCOME_DAYS: i64 = 3;
/// An invite that was queued but did not go out is tried again after this.
const RETRY_MINUTES: i64 = 120;
/// She tells someone how it went this long after the end, at most: late
/// events wait for the morning after quiet hours.
const AFTER_HOURS: i64 = 16;

/// Where an invite stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestStatus {
    /// A user she has not asked yet.
    Pending,
    /// Asked, no answer yet.
    Invited,
    Yes,
    No,
    Maybe,
    /// It started and they never answered.
    NoAnswer,
    /// It started before the invite could go out.
    Unsent,
}

impl GuestStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            GuestStatus::Pending => "pending",
            GuestStatus::Invited => "invited",
            GuestStatus::Yes => "yes",
            GuestStatus::No => "no",
            GuestStatus::Maybe => "maybe",
            GuestStatus::NoAnswer => "no_answer",
            GuestStatus::Unsent => "unsent",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim() {
            "pending" => GuestStatus::Pending,
            "invited" => GuestStatus::Invited,
            "yes" => GuestStatus::Yes,
            "no" => GuestStatus::No,
            "maybe" => GuestStatus::Maybe,
            "no_answer" => GuestStatus::NoAnswer,
            "unsent" => GuestStatus::Unsent,
            _ => return None,
        })
    }
}

/// The reader's own invite, as a line of her calendar feed.
pub(crate) fn feed_status(s: &str, locale: &str) -> Option<String> {
    let key = match GuestStatus::parse(s)? {
        GuestStatus::Yes => "engine-event-feed-yes",
        GuestStatus::No => "engine-event-feed-no",
        GuestStatus::Maybe => "engine-event-feed-maybe",
        GuestStatus::Invited => "engine-event-feed-invited",
        _ => return None,
    };
    Some(oshi_i18n::global().t(Some(locale), key))
}

fn status_of(g: &GuestRow) -> GuestStatus {
    GuestStatus::parse(&g.status).unwrap_or(GuestStatus::Pending)
}

#[derive(Default)]
pub(crate) struct EventState {
    pub list: RwLock<Arc<Vec<LifeEventRow>>>,
    /// One plan at a time.
    pub planning: tokio::sync::Mutex<()>,
    /// One change to the rows at a time.
    pub write: tokio::sync::Mutex<()>,
    /// When `answer_invite` last ran, per chat.
    pub by_tool: Mutex<HashMap<ChatId, DateTime<Utc>>>,
    /// Contacts as last read, to name guests.
    pub contacts: RwLock<Arc<Vec<Contact>>>,
}

/// What made her plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanTrigger {
    /// Her roll of that day.
    Roll(NaiveDate),
    /// The owner asked for one now.
    Owner,
}

/// What a plan gave: the event, or why there is none.
#[derive(Debug, Clone, Serialize)]
pub struct PlanOutcome {
    pub event: Option<ActivityView>,
    pub dropped: Option<String>,
    /// What was left out of the model's plan.
    pub notes: Vec<String>,
}

impl PlanOutcome {
    fn dropped(why: impl Into<String>) -> Self {
        Self {
            event: None,
            dropped: Some(why.into()),
            notes: Vec::new(),
        }
    }
}

/// The roll of today and whether it was made, for the API.
#[derive(Debug, Clone, Serialize)]
pub struct RollView {
    #[serde(flatten)]
    pub roll: EventRoll,
    /// It was rolled already; otherwise `plan` and `chance` are what it
    /// would give now.
    pub done: bool,
}

/// Changes to an event from the owner.
#[derive(Debug, Clone, Default)]
pub struct EventPatch {
    pub title: Option<String>,
    pub at: Option<DateTime<Utc>>,
    pub minutes: Option<u32>,
    pub note: Option<String>,
    pub cancel: bool,
    /// Answers set by hand: contact id and status.
    pub answers: Vec<(ContactId, GuestStatus)>,
}

/// An event as the model planned it, checked.
struct Plan {
    title: String,
    kind: EventKind,
    note: String,
    slot: FreeSlot,
    stay_start: DateTime<Utc>,
    minutes: u32,
    place: Option<String>,
    guests: Vec<Contact>,
    notes: Vec<String>,
}

/// One line without markup or template tokens, as calendar text.
fn prompt_safe(s: &str) -> String {
    oshi_memory::sanitize::clean(s)
        .replace("{{", "{")
        .replace("}}", "}")
        .replace("##", "#")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn text_of(v: &Value, k: &str) -> String {
    Some(raw_text(v, k))
        .filter(|s| !placeholder(s))
        .unwrap_or_default()
}

/// A field as text, "no" and "none" kept.
fn raw_text(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(|x| match x {
            Value::String(s) => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(if *b { "yes" } else { "no" }.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

fn number(v: Option<&Value>) -> Option<u32> {
    let v = v?;
    v.as_u64()
        .or_else(|| {
            v.as_f64()
                .filter(|f| f.is_finite() && *f > 0.0)
                .map(|f| f.round() as u64)
        })
        .or_else(|| {
            v.as_str().and_then(|s| {
                s.split(|c: char| !c.is_ascii_digit())
                    .find(|p| !p.is_empty())
                    .and_then(|p| p.parse().ok())
            })
        })
        .map(|n| n.min(u32::MAX as u64) as u32)
}

/// `S3`, `s3`, `3` or `S3: Thursday...` as an index from 0.
fn label_index(label: &str, prefix: char) -> Option<usize> {
    let t = label.trim().trim_start_matches(['"', '\'']);
    let t = t
        .strip_prefix(prefix)
        .or_else(|| t.strip_prefix(prefix.to_ascii_lowercase()))
        .unwrap_or(t);
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits
        .parse::<usize>()
        .ok()
        .filter(|n| *n >= 1)
        .map(|n| n - 1)
}

/// The first `HH:MM` in text like `2026-12-05T19:30`.
fn clock_in(text: &str) -> Option<(u32, u32, Option<bool>)> {
    let b = text.as_bytes();
    (0..b.len().saturating_sub(4)).find_map(|i| {
        let w = &b[i..i + 5];
        let ok = w[0].is_ascii_digit()
            && w[1].is_ascii_digit()
            && w[2] == b':'
            && w[3].is_ascii_digit()
            && w[4].is_ascii_digit();
        ok.then(|| time_of_day(std::str::from_utf8(w).ok()?))
            .flatten()
    })
}

/// The one free time on the weekday `text` names, holding `start` when it
/// is a time. For models that write the day instead of the label.
fn slot_by_day(text: &str, start: &str, slots: &[FreeSlot], tz: chrono_tz::Tz) -> Option<FreeSlot> {
    let words = fold_words(text);
    let clock = time_of_day(start)
        .or_else(|| start.split_whitespace().find_map(time_of_day))
        .or_else(|| clock_in(start));
    let found: Vec<FreeSlot> = slots
        .iter()
        .filter(|s| {
            let local = s.start.with_timezone(&tz);
            words.contains(&local.format("%A").to_string().to_lowercase())
                && clock.is_none_or(|(h, m, _)| {
                    local_at(tz, local.date_naive(), h, m)
                        .is_some_and(|t| s.start <= t && t < s.end)
                })
        })
        .copied()
        .collect();
    match found.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// Checks what the model planned against what it was offered.
fn read_plan(
    v: &Value,
    slots: &[FreeSlot],
    people: &[Contact],
    tz: chrono_tz::Tz,
) -> std::result::Result<Plan, String> {
    let v = v.get("event").filter(|e| e.is_object()).unwrap_or(v);
    let title = clean_title(&prompt_safe(&text_of(v, "title")));
    if title.is_empty() {
        return Err("the plan had no title".into());
    }
    let mut notes = Vec::new();
    let kind_text = text_of(v, "kind");
    let kind = match EventKind::parse(&kind_text) {
        Some(k) => k,
        None => {
            notes.push(format!(
                "the kind \"{kind_text}\" is unknown; taken as social"
            ));
            EventKind::Social
        }
    };
    let slot_text = text_of(v, "slot");
    let start_text = text_of(v, "start");
    let slot = label_index(&slot_text, 'S')
        .and_then(|i| slots.get(i).copied())
        .or_else(|| slot_by_day(&slot_text, &start_text, slots, tz))
        .ok_or_else(|| format!("\"{slot_text}\" is not one of the free times offered"))?;
    let day = slot.start.with_timezone(&tz).date_naive();
    let stay_start = if start_text.is_empty() {
        slot.start
    } else {
        let clock = time_of_day(&start_text)
            .or_else(|| start_text.split_whitespace().find_map(time_of_day))
            .or_else(|| clock_in(&start_text))
            .ok_or_else(|| format!("\"{start_text}\" is not a time"))?;
        let t = local_at(tz, day, clock.0, clock.1)
            .ok_or_else(|| format!("\"{start_text}\" does not exist that day"))?;
        // A few minutes early is the start of the slot.
        let t = if t < slot.start && slot.start - t <= Duration::minutes(15) {
            slot.start
        } else {
            t
        };
        if t < slot.start || t >= slot.end {
            return Err(format!(
                "it starts at {} but the free time {slot_text} is {} to {}",
                hm(t, tz),
                hm(slot.start, tz),
                hm(slot.end, tz)
            ));
        }
        t
    };
    // At most twice the usual length for its kind.
    let longest = (kind.typical_minutes() * 2).min(MAX_MINUTES);
    let minutes = number(v.get("minutes"))
        .filter(|m| *m > 0)
        .map(|m| m.clamp(30, longest))
        .unwrap_or_else(|| kind.typical_minutes());
    let place = Some(truncate_chars(
        &prompt_safe(&clean_name(&text_of(v, "place"))),
        80,
    ))
    .filter(|p| !p.is_empty());
    let note = truncate_chars(&prompt_safe(&text_of(v, "note")), 200);
    let labels: Vec<String> = match v
        .get("invite")
        .or_else(|| v.get("guests"))
        .or_else(|| v.get("people"))
    {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| match x {
                Value::String(s) => Some(s.trim().to_string()),
                Value::Object(_) => Some(text_of(x, "label")).filter(|s| !s.is_empty()),
                _ => None,
            })
            .collect(),
        Some(Value::String(s)) => s.split(',').map(|p| p.trim().to_string()).collect(),
        _ => Vec::new(),
    };
    let mut guests: Vec<Contact> = Vec::new();
    for l in labels.into_iter().filter(|l| !placeholder(l)) {
        let found = label_index(&l, 'P')
            .and_then(|i| people.get(i))
            .or_else(|| {
                people
                    .iter()
                    .find(|k| crate::contacts::match_score(k, &l) == 3)
            });
        match found {
            Some(k) if !guests.iter().any(|g| g.id == k.id) => guests.push(k.clone()),
            Some(_) => {}
            None => notes.push(format!("\"{l}\" is not on the list of people; left out")),
        }
    }
    if !kind.with_people() && !guests.is_empty() {
        notes.push(format!(
            "nobody is invited to an {} event; guests left out",
            kind.as_str()
        ));
        guests.clear();
    }
    if guests.len() > MAX_GUESTS {
        notes.push(format!("only the first {MAX_GUESTS} guests are kept"));
        guests.truncate(MAX_GUESTS);
    }
    Ok(Plan {
        title,
        kind,
        note,
        slot,
        stay_start,
        minutes,
        place,
        guests,
        notes,
    })
}

/// Up to [`MAX_SLOTS`] free times: the longest two of each day, in turn
/// over the days, soonest first.
fn pick_slots(all: Vec<FreeSlot>, tz: chrono_tz::Tz) -> Vec<FreeSlot> {
    let mut by_day: std::collections::BTreeMap<NaiveDate, Vec<FreeSlot>> = Default::default();
    // Whole quarter hours, so the times read like a person's.
    let q = 15 * 60;
    let round = |t: DateTime<Utc>, up: bool| {
        let s = t.timestamp();
        let r = if up { (s + q - 1) / q * q } else { s / q * q };
        DateTime::from_timestamp(r, 0).unwrap_or(t)
    };
    let all = all.into_iter().filter_map(|s| {
        let r = FreeSlot {
            start: round(s.start, true),
            end: round(s.end, false),
        };
        (r.minutes() >= MIN_SLOT).then_some(r)
    });
    for s in all {
        by_day
            .entry(s.start.with_timezone(&tz).date_naive())
            .or_default()
            .push(s);
    }
    for v in by_day.values_mut() {
        v.sort_by_key(|s| std::cmp::Reverse(s.minutes()));
        v.truncate(2);
    }
    let mut out = Vec::new();
    for round in 0..2 {
        for v in by_day.values() {
            if let Some(s) = v.get(round) {
                out.push(*s);
            }
        }
    }
    out.truncate(MAX_SLOTS);
    out.sort_by_key(|s| s.start);
    out
}

/// What she decides in her story for someone who is not a user: yes or
/// no, from the seed, when the event starts and the person, likelier yes
/// the closer they are.
fn story_answer(seed: u64, start: DateTime<Utc>, k: &Contact) -> GuestStatus {
    let mut rng = SplitMix64::from_parts(&[
        &seed.to_le_bytes(),
        b"guest",
        &start.timestamp().to_le_bytes(),
        k.id.to_string().as_bytes(),
    ]);
    let close = if k.bond.affection.is_finite() {
        f64::from(k.bond.affection.clamp(0.0, 1.0))
    } else {
        0.3
    };
    if rng.chance(0.55 + 0.35 * close) {
        GuestStatus::Yes
    } else {
        GuestStatus::No
    }
}

/// "Sara (your friend)", how she names someone to a friend.
fn person_phrase(name: &str, relation: &str) -> String {
    let name = clean_name(name);
    if relation.trim().is_empty() {
        name
    } else {
        format!("{name} ({})", clean_name(relation))
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// "Sara is coming." or "Sara and Marco are coming."
fn coming_sentence(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => format!("{one} is coming."),
        [rest @ .., last] => format!("{} and {last} are coming.", rest.join(", ")),
    }
}

/// "Sara was there." or "Sara and Marco were there."
fn there_sentence(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => format!("{one} was there."),
        [rest @ .., last] => format!("{} and {last} were there.", rest.join(", ")),
    }
}

/// Words that back an answer to an invite in what the person wrote.
fn backs(answer: GuestStatus, said: &str) -> bool {
    let text = format!(" {} ", fold_words(said).join(" "));
    let has = |list: &[&str]| list.iter().any(|p| text.contains(&format!(" {p} ")));
    let yes = has(&[
        "yes",
        "yeah",
        "yep",
        "yup",
        "sure",
        "ok",
        "okay",
        "of course",
        "definitely",
        "absolutely",
        "love to",
        "id love",
        "i d love",
        "would love",
        "count me in",
        "im in",
        "i m in",
        "ill come",
        "i ll come",
        "ill be there",
        "i ll be there",
        "sounds good",
        "sounds great",
        "why not",
        "si",
        "certo",
        "volentieri",
        "ci sto",
        "ci sono",
        "va bene",
    ]);
    let no = has(&[
        "no",
        "nope",
        "cant",
        "can t",
        "cannot",
        "can not",
        "wont",
        "won t",
        "not coming",
        "not going",
        "pass",
        "next time",
        "non posso",
        "purtroppo",
    ]);
    let maybe = has(&[
        "maybe",
        "might",
        "not sure",
        "perhaps",
        "probably",
        "let me see",
        "let me check",
        "forse",
        "vediamo",
    ]);
    match answer {
        GuestStatus::Yes => yes && !no && !maybe,
        GuestStatus::No => no,
        GuestStatus::Maybe => maybe,
        _ => false,
    }
}

fn answer_word(s: &str) -> Option<GuestStatus> {
    let w = fold_words(s);
    let first = w.first().map(String::as_str).unwrap_or_default();
    Some(match first {
        "yes" | "y" | "true" | "coming" | "accept" | "accepted" | "si" => GuestStatus::Yes,
        "no" | "n" | "false" | "decline" | "declined" | "not" => GuestStatus::No,
        "maybe" | "perhaps" | "unsure" => GuestStatus::Maybe,
        _ => return None,
    })
}

impl Engine {
    // ---- state ------------------------------------------------------------

    /// Every event she has.
    pub fn life_events(&self) -> Arc<Vec<LifeEventRow>> {
        self.inner
            .events
            .list
            .read()
            .map(|l| l.clone())
            .unwrap_or_default()
    }

    /// One event, from what is held in memory.
    pub fn life_event(&self, id: ActivityId) -> Option<LifeEventRow> {
        self.life_events()
            .iter()
            .find(|e| e.activity_id == id)
            .cloned()
    }

    pub(crate) async fn load_events(&self) -> Result<()> {
        let rows = self.inner.db.call(|c| store::all(c)).await?;
        if let Ok(mut l) = self.inner.events.list.write() {
            *l = Arc::new(rows);
        }
        Ok(())
    }

    /// Changes one event row with `f`, saved when `f` says it changed.
    async fn edit_event(
        &self,
        id: ActivityId,
        f: impl FnOnce(&mut LifeEventRow) -> bool,
    ) -> Result<Option<LifeEventRow>> {
        let _one = self.inner.events.write.lock().await;
        let Some(mut e) = self.inner.db.call(move |c| store::get(c, &id)).await? else {
            return Ok(None);
        };
        if !f(&mut e) {
            return Ok(Some(e));
        }
        e.updated_at = self.now().trunc_subsecs(0);
        let row = e.clone();
        self.inner.db.call(move |c| store::save(c, &row)).await?;
        self.load_events().await?;
        Ok(Some(e))
    }

    /// Her activity follows the answers: the guests who come are with her.
    async fn sync_guests(&self, e: &LifeEventRow) {
        let Ok(Some(mut a)) = self.activity(e.activity_id).await else {
            return;
        };
        let going: Vec<Companion> = e
            .guests
            .iter()
            .filter(|g| status_of(g) == GuestStatus::Yes)
            .map(|g| Companion {
                contact_id: g.contact_id,
                user_id: g.user_id,
                name: clean_name(&g.name),
            })
            .collect();
        if a.with == going {
            return;
        }
        a.with = going;
        a.updated_at = self.now().trunc_subsecs(0);
        if let Err(e) = self.store_activity(&a).await {
            tracing::warn!(error = %e, "could not save who comes to an event");
            return;
        }
        if let Err(e) = self.load_activities().await {
            tracing::warn!(error = %e, "could not reload activities");
        }
    }

    // ---- the roll ---------------------------------------------------------

    /// What fills her coming week, for the roll of `date`.
    async fn event_load(&self, now: DateTime<Utc>) -> EventLoad {
        let until = now + Duration::days(7);
        let planned = self
            .activity_list()
            .iter()
            .filter(|a| a.counts() && a.end > now && a.start < until)
            .count() as u32;
        let since = now - Duration::days(7);
        let recent = self
            .inner
            .db
            .call(move |c| store::created_since(c, since))
            .await
            .unwrap_or(0) as u32;
        EventLoad {
            planned,
            recent,
            mood: LifeSim::event_mood(&self.emotion()),
        }
    }

    /// Today's roll: done already, or what it would give now.
    pub async fn event_roll_today(&self) -> RollView {
        let now = self.now();
        let life = self.life();
        let today = now.with_timezone(&life.timezone()).date_naive();
        let last: Option<EventRoll> = self
            .inner
            .db
            .call(|c| settings::get(c, ROLL_KEY))
            .await
            .ok()
            .flatten();
        match last.filter(|r| r.date == today) {
            Some(roll) => RollView { roll, done: true },
            None => RollView {
                roll: life.event_roll(today, &self.event_load(now).await),
                done: false,
            },
        }
    }

    /// On the life tick: once a day, at the time the roll gives, she may
    /// decide to plan something.
    pub(crate) async fn event_roll_tick(&self, now: DateTime<Utc>) {
        let life = self.life();
        let today = now.with_timezone(&life.timezone()).date_naive();
        let last: Option<EventRoll> = self
            .inner
            .db
            .call(|c| settings::get(c, ROLL_KEY))
            .await
            .ok()
            .flatten();
        if last.is_some_and(|r| r.date >= today) {
            return;
        }
        let load = self.event_load(now).await;
        let roll = life.event_roll(today, &load);
        if now < roll.at {
            return;
        }
        let saved = roll.clone();
        if let Err(e) = self
            .inner
            .db
            .call(move |c| settings::set(c, ROLL_KEY, &saved, now))
            .await
        {
            tracing::warn!(error = %e, "could not keep the event roll");
            return;
        }
        tracing::info!(
            date = %roll.date,
            chance = roll.chance,
            draw = roll.draw,
            plan = roll.plan,
            capped = roll.capped,
            "event roll"
        );
        if let Some(d) = self.inner.debug.log.when_on() {
            d.record(
                oshi_core::debug::kind::EVENT_ROLL,
                None,
                None,
                format!(
                    "event roll {}: chance {:.3}, draw {:.3}: {}",
                    roll.date,
                    roll.chance,
                    roll.draw,
                    if roll.plan {
                        "she plans one"
                    } else if roll.capped {
                        "the weekly cap holds her back"
                    } else {
                        "nothing today"
                    }
                ),
                serde_json::json!({ "roll": roll, "load": {
                    "planned": load.planned, "recent": load.recent, "mood": load.mood,
                } }),
            );
        }
        if roll.plan {
            let _ = self
                .inner
                .background
                .send(crate::background::BackgroundJob::PlanEvent {
                    trigger: PlanTrigger::Roll(today),
                });
        }
    }

    // ---- planning ---------------------------------------------------------

    /// People she may invite: users who are enabled, not guests, reachable
    /// and open to her writing first, and her own people. Never someone
    /// she knows only from another person's chats. Closest first.
    async fn invite_candidates(&self) -> Vec<Contact> {
        let list = self.contact_list().await.unwrap_or_default();
        let mut out = Vec::new();
        for k in list {
            if k.learned_from.is_some() || clean_name(&k.name).is_empty() {
                continue;
            }
            if let Some(u) = k.user_id {
                let Ok(Some(user)) = self.inner.db.call(move |c| users::get(c, &u)).await else {
                    continue;
                };
                if !user.enabled
                    || user.role == UserRole::Guest
                    || !self.feature_enabled(&user, feature::INITIATIVE)
                    || self.contact_apps(Some(u)).await.is_empty()
                {
                    continue;
                }
            }
            out.push(k);
        }
        out.sort_by(|a, b| b.bond.preference().total_cmp(&a.bond.preference()));
        out.truncate(MAX_PEOPLE);
        out
    }

    fn people_lines(people: &[Contact]) -> String {
        if people.is_empty() {
            return "nobody".into();
        }
        people
            .iter()
            .enumerate()
            .map(|(i, k)| {
                let rel = if !k.relation.trim().is_empty() {
                    clean_name(&k.relation)
                } else if k.user_id.is_some() {
                    "someone she talks with".into()
                } else {
                    "someone she knows".into()
                };
                let close = match k.bond.affection {
                    a if a > 0.7 => "close",
                    a if a > 0.45 => "friendly",
                    _ => "not very close",
                };
                let reach = if k.user_id.is_some() {
                    "she texts them"
                } else {
                    "not on any app; she sees them in person"
                };
                format!(
                    "P{}: {} ({rel}; {close}; {reach})",
                    i + 1,
                    clean_name(&k.name)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn known_place_names(&self) -> String {
        let mut names: Vec<String> = self
            .places()
            .into_iter()
            .filter(|p| p.contact.is_none())
            .map(|p| match p.role {
                Some(PlaceRole::Home) => "home".to_string(),
                Some(PlaceRole::Work) => format!("work ({})", p.name),
                None => p.name,
            })
            .collect();
        names.extend(
            self.scenes()
                .into_iter()
                .filter(|s| {
                    s.place.is_none()
                        && !matches!(
                            s.kind,
                            crate::scenes::SceneKind::HerHome | crate::scenes::SceneKind::Home
                        )
                })
                .map(|s| s.name),
        );
        names.truncate(12);
        if names.is_empty() {
            "none yet".into()
        } else {
            names.join("; ")
        }
    }

    fn recent_lines(&self, now: DateTime<Utc>) -> String {
        let tz = self.config().character.tz();
        let from = now - Duration::days(7);
        let to = now + Duration::days(AHEAD_DAYS);
        let lines: Vec<String> = self
            .activity_list()
            .iter()
            .filter(|a| a.counts() && a.end > from && a.start < to)
            .take(12)
            .map(|a| {
                format!(
                    "- {} {}: {}",
                    a.start.with_timezone(&tz).format("%a %-d %b"),
                    hm(a.stay().0, tz),
                    a.summary()
                )
            })
            .collect();
        if lines.is_empty() {
            "nothing".into()
        } else {
            lines.join("\n")
        }
    }

    fn drop_incident(&self, detail: String) {
        self.record_incident(Incident::new(IncidentKind::EventDropped, detail), None);
    }

    /// Asks the model for one event of hers in the coming days, checks it
    /// against her free time and her contacts, and keeps it as one of her
    /// activities. A plan that does not fit is dropped and recorded.
    pub async fn plan_event(&self, trigger: PlanTrigger) -> Result<PlanOutcome> {
        let out = self.plan_event_now(trigger).await;
        if let Some(d) = self.inner.debug.log.when_on() {
            let by = match trigger {
                PlanTrigger::Roll(day) => format!("the roll of {day}"),
                PlanTrigger::Owner => "the owner".to_string(),
            };
            let (summary, body) = match &out {
                Ok(o) => match (&o.event, &o.dropped) {
                    (Some(e), _) => (
                        format!("event planned after {by}: {}", e.activity.title),
                        serde_json::to_value(o).unwrap_or_default(),
                    ),
                    (None, Some(why)) => (
                        format!("event dropped after {by}: {why}"),
                        serde_json::to_value(o).unwrap_or_default(),
                    ),
                    _ => (format!("no event after {by}"), serde_json::Value::Null),
                },
                Err(e) => (
                    format!("event planning failed after {by}: {e}"),
                    serde_json::json!({ "error": e.to_string() }),
                ),
            };
            d.record(
                oshi_core::debug::kind::EVENT_PLAN,
                None,
                None,
                summary,
                body,
            );
        }
        out
    }

    async fn plan_event_now(&self, trigger: PlanTrigger) -> Result<PlanOutcome> {
        let _one = self.inner.events.planning.lock().await;
        let cfg = self.config();
        let now = self.now().trunc_subsecs(0);
        let life = self.life();
        let tz = life.timezone();
        let slots = pick_slots(
            life.free_slots(
                now + Duration::hours(LEAD_HOURS),
                now + Duration::days(AHEAD_DAYS),
                MIN_SLOT,
            ),
            tz,
        );
        if slots.is_empty() {
            tracing::info!("no free time for an event in the coming week");
            return Ok(PlanOutcome::dropped(
                "she has no free time in the coming week",
            ));
        }
        let people = self.invite_candidates().await;
        let slot_lines: Vec<String> = slots
            .iter()
            .enumerate()
            .map(|(i, s)| {
                format!(
                    "S{}: {}, {} to {} ({})",
                    i + 1,
                    s.start.with_timezone(&tz).format("%A %-d %B"),
                    hm(s.start, tz),
                    hm(s.end, tz),
                    oshi_travel::route::human_minutes(s.minutes().max(0) as u32)
                )
            })
            .collect();
        let persona = truncate_chars(&self.personality_for_prompt(), 1500);
        let hobbies = if cfg.character.hobbies.is_empty() {
            "none set".to_string()
        } else {
            cfg.character.hobbies.join(", ")
        };
        let system = self.inner.prompts.render(
            "event_plan",
            &[
                ("name", &cfg.character.name),
                ("persona", &persona),
                ("sociability", &format!("{:.1}", cfg.character.sociability)),
                ("mood", &self.emotion().describe()),
                ("hobbies", &hobbies),
                (
                    "today",
                    &now.with_timezone(&tz)
                        .format("%A %-d %B %Y, %H:%M")
                        .to_string(),
                ),
                ("slots", &slot_lines.join("\n")),
                ("people", &Self::people_lines(&people)),
                ("places", &self.known_place_names()),
                ("recent", &self.recent_lines(now)),
            ],
        );
        let answer = self
            .llm()
            .background
            .complete_json(&system, "Plan one event now.")
            .await;
        let v = match answer {
            Ok(v) => v,
            Err(e) => {
                let why = format!("the model gave no plan: {}", e.message);
                self.drop_incident(format!("event dropped: {why}"));
                return Ok(PlanOutcome::dropped(why));
            }
        };
        tracing::debug!(plan = %v, "event plan from the model");
        let plan = match read_plan(&v, &slots, &people, tz) {
            Ok(p) => p,
            Err(why) => {
                self.drop_incident(format!("event dropped: {why}"));
                return Ok(PlanOutcome::dropped(why));
            }
        };
        let input = ActivityInput {
            title: plan.title.clone(),
            kind: plan.kind.activity(),
            minutes: plan.minutes,
            at: Some(plan.stay_start),
            place: plan.place.clone(),
            with: Vec::new(),
            steps: Vec::new(),
            decided_by: DecidedBy {
                by: Decider::Event,
                user_id: None,
                chat_id: None,
                platform: None,
            },
            geocode: cfg.travel.enabled,
        };
        let (a, mut notes) = match self
            .plan_activity_in(input, Some((plan.slot.start, plan.slot.end)))
            .await
        {
            Ok(x) => x,
            Err(e) => {
                let why = match e {
                    crate::activities::ActivityError::Invalid(m) => m,
                    crate::activities::ActivityError::Conflict(o) => {
                        format!("it overlaps {}", o.summary())
                    }
                    _ => "it could not be planned".into(),
                };
                self.drop_incident(format!("event dropped: {} ({why})", plan.title));
                return Ok(PlanOutcome::dropped(why));
            }
        };
        let seed = cfg.character.seed;
        let guests: Vec<GuestRow> = plan
            .guests
            .iter()
            .map(|k| {
                let (status, answered) = match k.user_id {
                    Some(_) => (GuestStatus::Pending, None),
                    None => (story_answer(seed, a.start, k), Some(now)),
                };
                GuestRow {
                    contact_id: k.id,
                    user_id: k.user_id,
                    name: k.name.clone(),
                    status: status.as_str().into(),
                    queued_at: None,
                    invited_at: None,
                    platform: None,
                    chat_id: None,
                    answered_at: answered,
                }
            })
            .collect();
        let row = LifeEventRow {
            activity_id: a.id,
            kind: plan.kind.as_str().into(),
            note: plan.note.clone(),
            origin: match trigger {
                PlanTrigger::Roll(_) => "roll".into(),
                PlanTrigger::Owner => "owner".into(),
            },
            roll_date: match trigger {
                PlanTrigger::Roll(d) => Some(d.to_string()),
                PlanTrigger::Owner => None,
            },
            outcome: None,
            outcome_at: None,
            before_user: None,
            before_at: None,
            after_user: None,
            after_at: None,
            guests,
            created_at: now,
            updated_at: now,
        };
        let saved = row.clone();
        if let Err(e) = self.inner.db.call(move |c| store::save(c, &saved)).await {
            let id = a.id;
            let _ = self
                .inner
                .db
                .call(move |c| oshi_store::activities::delete(c, &id))
                .await;
            let _ = self.load_activities().await;
            return Err(e);
        }
        self.load_events().await?;
        self.sync_guests(&row).await;
        if !plan.notes.is_empty() {
            self.drop_incident(format!(
                "event {} kept, but: {}",
                plan.title,
                plan.notes.join("; ")
            ));
        }
        notes.extend(plan.notes);
        let a = self
            .activity(a.id)
            .await?
            .ok_or_else(|| Error::not_found("event"))?;
        self.activity_event(&a, "planned");
        tracing::info!(event = %a.id, title = %a.title, start = %a.start, guests = row.guests.len(), "she planned an event");
        Ok(PlanOutcome {
            event: Some(self.activity_view(&a)),
            dropped: None,
            notes,
        })
    }

    // ---- as time passes ---------------------------------------------------

    /// On the life tick: when an event starts, invites without an answer
    /// are closed; when it ends, she writes down how it went.
    pub(crate) async fn event_tick(&self, now: DateTime<Utc>) {
        let acts = self.activity_list();
        for e in self.life_events().iter() {
            let Some(a) = acts.iter().find(|a| a.id == e.activity_id && a.counts()) else {
                continue;
            };
            let started = a.start <= now;
            let open = e
                .guests
                .iter()
                .any(|g| matches!(status_of(g), GuestStatus::Pending | GuestStatus::Invited));
            let ended = a.end <= now && e.outcome_at.is_none();
            if !(started && open) && !ended {
                continue;
            }
            let changed = self
                .edit_event(e.activity_id, |e| {
                    let mut changed = false;
                    if started {
                        for g in &mut e.guests {
                            let next = match status_of(g) {
                                GuestStatus::Pending => GuestStatus::Unsent,
                                GuestStatus::Invited => GuestStatus::NoAnswer,
                                _ => continue,
                            };
                            g.status = next.as_str().into();
                            changed = true;
                        }
                    }
                    if ended && e.outcome_at.is_none() {
                        e.outcome_at = Some(now);
                        changed = true;
                    }
                    changed
                })
                .await;
            if let Err(err) = changed {
                tracing::warn!(error = %err, "could not move an event on");
                continue;
            }
            if ended {
                let _ = self
                    .inner
                    .background
                    .send(crate::background::BackgroundJob::EventOutcome { id: a.id });
            }
            self.activity_event(a, "changed");
        }
    }

    /// Writes how an event went, in her words, on the event. Never memory.
    pub(crate) async fn write_outcome(&self, id: ActivityId) -> Result<()> {
        let Some(e) = self.life_event(id) else {
            return Ok(());
        };
        let Some(a) = self.activity(id).await? else {
            return Ok(());
        };
        if !a.counts() || e.outcome.is_some() {
            return Ok(());
        }
        let cfg = self.config();
        let tz = cfg.character.tz();
        let people = self.coming(&e, None, ChatKind::Private);
        let place = a
            .place
            .as_ref()
            .map(|p| clean_name(&p.name))
            .unwrap_or_else(|| "not set".into());
        let system = self.inner.prompts.render(
            "event_outcome",
            &[
                ("name", &cfg.character.name),
                (
                    "persona",
                    &truncate_chars(&self.personality_for_prompt(), 1200),
                ),
                ("event", &a.title),
                (
                    "when",
                    &format!(
                        "{} {} to {}",
                        a.start.with_timezone(&tz).format("%A %-d %B"),
                        hm(a.stay().0, tz),
                        hm(a.stay().1, tz)
                    ),
                ),
                ("place", &place),
                (
                    "people",
                    &if people.is_empty() {
                        "just her".to_string()
                    } else {
                        people.join(", ")
                    },
                ),
                (
                    "note",
                    if e.note.is_empty() {
                        "nothing more"
                    } else {
                        &e.note
                    },
                ),
            ],
        );
        let v = match self
            .llm()
            .background
            .complete_json(&system, "Write how it went.")
            .await
        {
            Ok(v) => v,
            Err(err) => {
                tracing::warn!(error = %err, "no outcome for an event");
                return Ok(());
            }
        };
        let raw = v
            .get("outcome")
            .and_then(|x| x.as_str())
            .or_else(|| v.as_str())
            .unwrap_or_default();
        let text = truncate_chars(
            &prompt_safe(&raw.replace("**", "")).replace(['\n', '\r'], " "),
            500,
        );
        let checked = oshi_memory::sanitize::sanitize_item(&text).map_err(|r| format!("{r:?}"));
        let problems = oshi_watcher::memory_guard::check_items(std::slice::from_ref(&text));
        let text = match checked {
            Ok(t) if problems.is_empty() && !t.trim().is_empty() => t,
            Ok(_) | Err(_) => {
                self.drop_incident(format!("how {} went was refused", a.title));
                return Ok(());
            }
        };
        self.edit_event(id, |e| {
            e.outcome = Some(text.clone());
            true
        })
        .await?;
        self.activity_event(&a, "outcome");
        tracing::info!(event = %id, "she wrote down how an event went");
        Ok(())
    }

    // ---- writing first ----------------------------------------------------

    /// Users she could tell about an event, closest first. Before it: the
    /// ones who said yes, then everyone not on the guest list. After it:
    /// only people who were not there and were not asked.
    async fn talk_candidates(&self, e: &LifeEventRow, after: bool) -> Vec<User> {
        let contacts = self.contact_list().await.unwrap_or_default();
        let pref = |u: &UserId| {
            contacts
                .iter()
                .find(|k| k.user_id == Some(*u))
                .map_or(0.0, |k| k.bond.preference())
        };
        let all = self
            .inner
            .db
            .call(|c| users::list(c))
            .await
            .unwrap_or_default();
        let guest = |u: &UserId| e.guests.iter().find(|g| g.user_id == Some(*u));
        let mut yes: Vec<User> = Vec::new();
        let mut rest: Vec<User> = Vec::new();
        for u in all {
            match guest(&u.id).map(status_of) {
                Some(GuestStatus::Yes) if !after => yes.push(u),
                Some(_) => {}
                None => rest.push(u),
            }
        }
        yes.sort_by(|a, b| pref(&b.id).total_cmp(&pref(&a.id)));
        rest.sort_by(|a, b| pref(&b.id).total_cmp(&pref(&a.id)));
        yes.extend(rest);
        yes
    }

    /// On the life tick, with initiative on: invites to users, and talking
    /// about an event the evening before or that morning, and after it.
    /// Each is a message she writes first, within the same limits.
    pub(crate) async fn event_initiatives(
        &self,
        now: DateTime<Utc>,
        scheduled: &mut Vec<Job>,
    ) -> Result<()> {
        let events = self.life_events();
        if events.is_empty() {
            return Ok(());
        }
        let life = self.life();
        let tz = life.timezone();
        let today = her_day(self, now);
        let mut busy = busy_users(self);
        let acts = self.activity_list();
        for e in events.iter() {
            let Some(a) = acts.iter().find(|a| a.id == e.activity_id && a.counts()) else {
                continue;
            };
            // Invites, while there is time to answer.
            if a.start > now + Duration::minutes(30) {
                for g in &e.guests {
                    let Some(uid) = g.user_id else {
                        continue;
                    };
                    if status_of(g) != GuestStatus::Pending
                        || g.queued_at
                            .is_some_and(|t| now - t < Duration::minutes(RETRY_MINUTES))
                        || busy.contains(&uid)
                    {
                        continue;
                    }
                    let Ok(Some(u)) = self.inner.db.call(move |c| users::get(c, &uid)).await else {
                        continue;
                    };
                    if !may_write_first(self, &u, &busy) {
                        continue;
                    }
                    let Some(ctx) =
                        initiative_context(self, &u, now, &today, Duration::zero(), 0.0).await?
                    else {
                        continue;
                    };
                    if !life.may_follow_up(&ctx) {
                        continue;
                    }
                    let contact = g.contact_id;
                    self.edit_event(e.activity_id, |e| {
                        for g in e.guests.iter_mut().filter(|g| g.contact_id == contact) {
                            g.queued_at = Some(now);
                        }
                        true
                    })
                    .await?;
                    tracing::info!(user = %u.display_name, event = %a.title, "she will send an invite");
                    queue_initiative(self, scheduled, &ctx, uid, InitiativeReason::EventInvite);
                    busy.push(uid);
                }
            }
            // The evening before or that morning, up to an hour before.
            let (stay, _) = a.stay();
            let eve = stay
                .with_timezone(&tz)
                .date_naive()
                .pred_opt()
                .and_then(|d| local_at(tz, d, 17, 0));
            let before = e.before_at.is_none()
                && eve.is_some_and(|t| now >= t)
                && now < stay - Duration::hours(1);
            // From half an hour after it ends, for a few hours.
            let after = e.after_at.is_none()
                && a.end <= now - Duration::minutes(30)
                && now - a.end <= Duration::hours(AFTER_HOURS)
                && (e.outcome.is_some()
                    || e.outcome_at
                        .is_some_and(|t| now - t >= Duration::minutes(10)));
            if !before && !after {
                continue;
            }
            let reason = if after {
                InitiativeReason::EventAfter
            } else {
                InitiativeReason::EventBefore
            };
            for u in self.talk_candidates(e, after).await {
                if !may_write_first(self, &u, &busy) {
                    continue;
                }
                let Some(ctx) =
                    initiative_context(self, &u, now, &today, Duration::zero(), 0.0).await?
                else {
                    continue;
                };
                if !life.may_follow_up(&ctx) {
                    continue;
                }
                let uid = u.id;
                self.edit_event(e.activity_id, |e| {
                    if after {
                        e.after_user = Some(uid);
                        e.after_at = Some(now);
                    } else {
                        e.before_user = Some(uid);
                        e.before_at = Some(now);
                    }
                    true
                })
                .await?;
                tracing::info!(user = %u.display_name, event = %a.title, reason = reason.as_str(), "she will talk about her event");
                queue_initiative(self, scheduled, &ctx, uid, reason);
                busy.push(uid);
                break;
            }
        }
        Ok(())
    }

    /// The people coming to `e`, as she would name them in a chat of
    /// `kind` with `me`: her own people with who they are to her, users by
    /// name and only once they said yes. `me` is left out.
    fn coming(&self, e: &LifeEventRow, me: Option<&User>, kind: ChatKind) -> Vec<String> {
        let asker = Asker::in_chat(me, kind);
        let contacts = self.life_contacts();
        e.guests
            .iter()
            .filter(|g| status_of(g) == GuestStatus::Yes)
            .filter(|g| me.is_none_or(|u| g.user_id != Some(u.id)))
            .filter_map(|g| {
                let k = contacts.iter().find(|k| k.id == g.contact_id);
                if k.is_some_and(|k| reach(k, &asker) == Reach::Hidden) {
                    return None;
                }
                let relation = match (g.user_id, k) {
                    (None, Some(k)) => k.relation.clone(),
                    _ => String::new(),
                };
                Some(person_phrase(&g.name, &relation))
            })
            .collect()
    }

    /// Contacts as last read, for naming guests without a database call.
    fn life_contacts(&self) -> Vec<Contact> {
        self.inner
            .events
            .contacts
            .read()
            .map(|c| c.as_ref().clone())
            .unwrap_or_default()
    }

    /// What she reads when she writes first about an event.
    pub(crate) async fn event_cue(
        &self,
        user: &User,
        reason: InitiativeReason,
        now: DateTime<Utc>,
    ) -> Option<String> {
        self.refresh_life_contacts().await;
        let tz = self.config().character.tz();
        let acts = self.activity_list();
        let recent = |t: Option<DateTime<Utc>>| t.is_some_and(|t| now - t <= Duration::hours(6));
        let events = self.life_events();
        let (e, a) = events
            .iter()
            .filter_map(|e| {
                let a = acts.iter().find(|a| a.id == e.activity_id)?;
                let ok = match reason {
                    InitiativeReason::EventInvite => e.guests.iter().any(|g| {
                        g.user_id == Some(user.id)
                            && status_of(g) == GuestStatus::Pending
                            && recent(g.queued_at)
                    }),
                    InitiativeReason::EventBefore => {
                        e.before_user == Some(user.id) && recent(e.before_at)
                    }
                    InitiativeReason::EventAfter => {
                        e.after_user == Some(user.id) && recent(e.after_at)
                    }
                    _ => false,
                };
                ok.then_some((e.clone(), a.clone()))
            })
            .max_by_key(|(e, _)| e.updated_at)?;
        let name = clean_name(&user.display_name);
        let (stay, _) = a.stay();
        let when = format!("{} at {}", day_word(stay, now, tz), hm(stay, tz));
        let place = a
            .place
            .as_ref()
            .filter(|p| !p.home)
            .map(|p| format!(" at {}", clean_name(&p.name)))
            .unwrap_or_default();
        let others = coming_sentence(&self.coming(&e, Some(user), ChatKind::Private));
        let mine = e
            .guests
            .iter()
            .find(|g| g.user_id == Some(user.id))
            .map(status_of);
        Some(match reason {
            InitiativeReason::EventInvite => self.inner.prompts.render(
                "event_invite",
                &[
                    ("user", &name),
                    ("event", &a.title),
                    ("when", &when),
                    ("place", &place),
                    (
                        "note",
                        &if e.note.is_empty() {
                            String::new()
                        } else {
                            format!("{}. ", capitalized(e.note.trim_end_matches('.')))
                        },
                    ),
                    (
                        "others",
                        &if others.is_empty() {
                            String::new()
                        } else {
                            format!("{others} ")
                        },
                    ),
                ],
            ),
            InitiativeReason::EventBefore => self.inner.prompts.render(
                "event_before",
                &[
                    ("event", &a.title),
                    ("when", &when),
                    ("place", &place),
                    (
                        "others",
                        &if others.is_empty() {
                            String::new()
                        } else {
                            format!(" {others}")
                        },
                    ),
                    (
                        "status",
                        &match mine {
                            Some(GuestStatus::Yes) => format!(" {name} said they are coming."),
                            _ => String::new(),
                        },
                    ),
                ],
            ),
            _ => {
                let ago = human_gap((now - a.end).max(Duration::minutes(1)));
                let there = there_sentence(&self.coming(&e, Some(user), ChatKind::Private));
                let with = if there.is_empty() {
                    String::new()
                } else {
                    format!(" {there}")
                };
                let outcome = match &e.outcome {
                    Some(o) => format!("How it went: {o} "),
                    None => String::new(),
                };
                self.inner.prompts.render(
                    "event_after",
                    &[
                        ("event", &a.title),
                        ("place", &place),
                        ("ago", &ago),
                        ("others", &with),
                        ("outcome", &outcome),
                        ("user", &name),
                    ],
                )
            }
        })
    }

    /// After an invite went out: the guest is invited, on that app.
    pub(crate) async fn invite_sent(&self, user: UserId, chat: &Chat, at: DateTime<Utc>) {
        let now = self.now();
        let due = self
            .life_events()
            .iter()
            .filter_map(|e| {
                let g = e.guests.iter().find(|g| {
                    g.user_id == Some(user)
                        && status_of(g) == GuestStatus::Pending
                        && g.queued_at.is_some_and(|t| now - t <= Duration::hours(6))
                })?;
                Some((e.activity_id, g.contact_id, g.queued_at))
            })
            .max_by_key(|(_, _, q)| *q);
        let Some((id, contact, _)) = due else {
            return;
        };
        let (chat_id, platform) = (chat.id, chat.platform.to_string());
        let done = self
            .edit_event(id, |e| {
                for g in e.guests.iter_mut().filter(|g| g.contact_id == contact) {
                    g.status = GuestStatus::Invited.as_str().into();
                    g.invited_at = Some(at);
                    g.chat_id = Some(chat_id);
                    g.platform = Some(platform.clone());
                }
                true
            })
            .await;
        match done {
            Ok(Some(_)) => {
                if let Ok(Some(a)) = self.activity(id).await {
                    self.activity_event(&a, "invited");
                }
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "could not mark an invite as sent"),
        }
    }

    async fn refresh_life_contacts(&self) {
        let list = self.contact_list().await.unwrap_or_default();
        if let Ok(mut c) = self.inner.events.contacts.write() {
            *c = Arc::new(list);
        }
    }

    /// Lines for "Right now" (her plans list the events already): in a
    /// private chat, where the person she talks with stands on the events
    /// she invited them to; and how her events of the last days went.
    pub(crate) fn event_lines(
        &self,
        chat: &Chat,
        user: Option<&User>,
        now: DateTime<Utc>,
    ) -> String {
        let events = self.life_events();
        if events.is_empty() {
            return String::new();
        }
        let tz = self.config().character.tz();
        let acts = self.activity_list();
        let mut invited: Vec<(DateTime<Utc>, String)> = Vec::new();
        let mut lately: Vec<(DateTime<Utc>, String)> = Vec::new();
        for e in events.iter() {
            let Some(a) = acts.iter().find(|a| a.id == e.activity_id && a.counts()) else {
                continue;
            };
            let (stay, _) = a.stay();
            if a.start > now
                && chat.kind == ChatKind::Private
                && let Some(u) = user
                && let Some(g) = e.guests.iter().find(|g| g.user_id == Some(u.id))
            {
                let n = clean_name(&u.display_name);
                let what = format!(
                    "{} ({} at {})",
                    a.title,
                    day_word(stay, now, tz),
                    hm(stay, tz)
                );
                let line = match status_of(g) {
                    GuestStatus::Pending => {
                        format!("You want to invite {n} to {what} and have not asked yet.")
                    }
                    GuestStatus::Invited => format!(
                        "You invited {n} to {what}; no answer yet. When they answer, note it with answer_invite."
                    ),
                    GuestStatus::Yes => format!("{n} is coming to {what}."),
                    GuestStatus::No => format!("{n} cannot come to {what}."),
                    GuestStatus::Maybe => format!("{n} might come to {what}."),
                    GuestStatus::NoAnswer | GuestStatus::Unsent => continue,
                };
                invited.push((stay, line));
            } else if a.end <= now && now - a.end <= Duration::days(OUTCOME_DAYS) {
                if let Some(o) = &e.outcome {
                    lately.push((
                        a.end,
                        format!("How {} went ({}): {o}", a.title, day_word(a.end, now, tz)),
                    ));
                }
                // They never answered; she may bring it up.
                if chat.kind == ChatKind::Private
                    && let Some(u) = user
                    && e.guests
                        .iter()
                        .any(|g| g.user_id == Some(u.id) && status_of(g) == GuestStatus::NoAnswer)
                {
                    lately.push((
                        a.end,
                        format!(
                            "You invited {} to {} ({}) and they never answered.",
                            clean_name(&u.display_name),
                            a.title,
                            day_word(stay, now, tz)
                        ),
                    ));
                }
            }
        }
        invited.sort_by_key(|(t, _)| *t);
        lately.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
        invited
            .into_iter()
            .take(3)
            .chain(lately.into_iter().take(3))
            .map(|(_, l)| l)
            .collect::<Vec<_>>()
            .join("\n")
    }

    // ---- answers ----------------------------------------------------------

    /// Events `user` is invited to that have not started.
    pub(crate) fn open_invites(&self, user: UserId) -> Vec<(LifeEventRow, PlannedActivity)> {
        let now = self.now();
        let acts = self.activity_list();
        self.life_events()
            .iter()
            .filter(|e| e.guests.iter().any(|g| g.user_id == Some(user)))
            .filter_map(|e| {
                let a = acts
                    .iter()
                    .find(|a| a.id == e.activity_id && a.counts() && a.start > now)?;
                Some((e.clone(), a.clone()))
            })
            .collect()
    }

    pub(crate) fn answer_invite_tool(&self, user: &User) -> Option<ToolSpec> {
        let open = self.open_invites(user.id);
        if open.is_empty() {
            return None;
        }
        let tz = self.config().character.tz();
        let now = self.now();
        let list: Vec<String> = open
            .iter()
            .map(|(_, a)| {
                format!(
                    "{} ({} {})",
                    a.title,
                    day_word(a.stay().0, now, tz),
                    hm(a.stay().0, tz)
                )
            })
            .collect();
        Some(ToolSpec {
            name: ANSWER_INVITE.into(),
            description: format!(
                "Call this when {} answers your invitation, yes, no or maybe, so their answer goes in your plans. You invited them to: {}.",
                clean_name(&user.display_name),
                list.join("; ")
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "event": {"type": "string", "description": "Which one, by a word of its title", "examples": [open[0].1.title.clone()]},
                    "answer": {"type": "string", "enum": ["yes", "no", "maybe"], "examples": ["yes"]}
                },
                "required": ["answer"]
            }),
            owner: ToolOwner::Engine,
            feature: None,
        })
    }

    /// The open invite `text` names, or the only one.
    fn pick_invite(
        open: &[(LifeEventRow, PlannedActivity)],
        text: &str,
    ) -> Option<(LifeEventRow, PlannedActivity)> {
        if open.len() == 1 {
            return open.first().cloned();
        }
        let words: Vec<String> = fold_words(text)
            .into_iter()
            .filter(|w| w.len() >= 3)
            .collect();
        open.iter()
            .map(|(e, a)| {
                let own = fold_words(&a.title);
                (words.iter().filter(|w| own.contains(w)).count(), (e, a))
            })
            .filter(|(n, _)| *n > 0)
            .max_by_key(|(n, _)| *n)
            .map(|(_, (e, a))| (e.clone(), a.clone()))
    }

    /// Sets one guest's answer. Her activity follows: who says yes comes.
    pub async fn set_event_answer(
        &self,
        id: ActivityId,
        contact: ContactId,
        status: GuestStatus,
        chat: Option<&Chat>,
    ) -> Result<Option<LifeEventRow>> {
        let now = self.now().trunc_subsecs(0);
        let where_ = chat.map(|c| (c.id, c.platform.to_string()));
        let e = self
            .edit_event(id, |e| {
                let Some(g) = e.guests.iter_mut().find(|g| g.contact_id == contact) else {
                    return false;
                };
                g.status = status.as_str().into();
                g.answered_at = Some(now);
                if let Some((c, p)) = &where_
                    && g.chat_id.is_none()
                {
                    g.chat_id = Some(*c);
                    g.platform = Some(p.clone());
                }
                true
            })
            .await?;
        if let Some(e) = &e {
            self.sync_guests(e).await;
            if let Ok(Some(a)) = self.activity(id).await {
                self.activity_event(&a, "answered");
            }
        }
        Ok(e)
    }

    fn answered_text(&self, a: &PlannedActivity, name: &str, s: GuestStatus) -> String {
        let tz = self.config().character.tz();
        let when = format!(
            "{} {}",
            day_word(a.stay().0, self.now(), tz),
            hm(a.stay().0, tz)
        );
        let what = match s {
            GuestStatus::Yes => format!("{name} is coming to {} ({when})", a.title),
            GuestStatus::No => format!("{name} cannot come to {} ({when})", a.title),
            _ => format!("{name} might come to {} ({when})", a.title),
        };
        format!("Noted: {what}. Say it in your own words.")
    }

    /// `answer_invite` in a chat with `user`: only their own answer.
    pub(crate) async fn answer_invite_call(
        &self,
        chat: &Chat,
        user: Option<&User>,
        args: &Value,
    ) -> String {
        let Some(u) = user else {
            return "You cannot do that here.".into();
        };
        let open = self.open_invites(u.id);
        if open.is_empty() {
            return "You have not invited them to anything coming up.".into();
        }
        let Some(answer) = answer_word(&raw_text(args, "answer")) else {
            return "Say yes, no or maybe.".into();
        };
        let Some((e, a)) = Self::pick_invite(&open, &text_of(args, "event")) else {
            let titles: Vec<&str> = open.iter().map(|(_, a)| a.title.as_str()).collect();
            return format!("Say which one: {}.", titles.join(", "));
        };
        let Some(g) = e.guests.iter().find(|g| g.user_id == Some(u.id)) else {
            return "They are not invited to that.".into();
        };
        match self
            .set_event_answer(a.id, g.contact_id, answer, Some(chat))
            .await
        {
            Ok(_) => {
                if let Ok(mut m) = self.inner.events.by_tool.lock() {
                    m.insert(chat.id, self.now());
                }
                tracing::info!(event = %a.id, user = %u.display_name, answer = answer.as_str(), "invite answered with the tool");
                self.answered_text(&a, &clean_name(&u.display_name), answer)
            }
            Err(_) => "That did not work right now.".into(),
        }
    }

    /// Added to the appraisal instructions while `user` has open invites.
    pub(crate) fn invite_rule(&self, user: UserId) -> Option<String> {
        let open = self.open_invites(user);
        if open.is_empty() {
            return None;
        }
        let titles: Vec<String> = open
            .iter()
            .map(|(_, a)| format!("\"{}\"", a.title))
            .collect();
        Some(format!(
            "\n- Also add \"invite\": when the user answers her invitation to {} in this exchange, {{\"event\": \"its title\", \"answer\": \"yes\", \"no\" or \"maybe\"}}; otherwise null. Only their own clear answer counts; a question about it is not an answer.",
            titles.join(" or ")
        ))
    }

    /// The appraisal says the person answered an invite she sent. Kept only
    /// when their words back the answer and her tool did not take it.
    pub(crate) async fn invite_from_appraisal(
        &self,
        user: UserId,
        chat_id: ChatId,
        said_at: DateTime<Utc>,
        user_text: &str,
        v: &Value,
    ) {
        let Some(inv) = v.get("invite").filter(|x| !x.is_null()) else {
            return;
        };
        let (event, answer) = match inv {
            Value::String(s) => (String::new(), answer_word(s)),
            _ => (text_of(inv, "event"), answer_word(&raw_text(inv, "answer"))),
        };
        let Some(answer) = answer else {
            return;
        };
        if !backs(answer, user_text) {
            tracing::debug!(
                answer = answer.as_str(),
                "an invite answer the words do not back"
            );
            return;
        }
        let touched = self
            .inner
            .events
            .by_tool
            .lock()
            .ok()
            .and_then(|m| m.get(&chat_id).copied())
            .is_some_and(|t| t >= said_at);
        if touched {
            return;
        }
        let open = self.open_invites(user);
        let Some((e, a)) = Self::pick_invite(&open, &event) else {
            return;
        };
        let Some(g) = e.guests.iter().find(|g| g.user_id == Some(user)) else {
            return;
        };
        if status_of(g) == answer {
            return;
        }
        let chat = crate::turn::load_chat(self, chat_id).await.ok();
        match self
            .set_event_answer(a.id, g.contact_id, answer, chat.as_ref())
            .await
        {
            Ok(_) => {
                tracing::info!(event = %a.id, answer = answer.as_str(), "caught an invite answer after the reply")
            }
            Err(e) => tracing::debug!(error = %e, "an invite answer was not kept"),
        }
    }

    // ---- the owner --------------------------------------------------------

    /// Changes an event: what its activity takes (title, time, length,
    /// cancel), its note, and answers by hand.
    pub async fn change_event(
        &self,
        id: ActivityId,
        p: EventPatch,
    ) -> Result<(PlannedActivity, Vec<String>)> {
        let tz = self.config().character.tz();
        if self.life_event(id).is_none() {
            return Err(Error::not_found(format!("event {id}")));
        }
        let mut notes = Vec::new();
        if p.title.is_some() || p.at.is_some() || p.minutes.is_some() || p.cancel {
            let (_, what) = self
                .change_activity(
                    id,
                    ActivityChange {
                        title: p.title,
                        at: p.at,
                        minutes: p.minutes,
                        step: None,
                        cancel: p.cancel,
                    },
                )
                .await
                .map_err(|e| e.into_error(tz))?;
            notes.push(what);
        }
        if let Some(n) = p.note {
            let n = truncate_chars(&prompt_safe(&n), 200);
            self.edit_event(id, |e| {
                e.note = n;
                true
            })
            .await?;
        }
        for (contact, status) in p.answers {
            if self
                .set_event_answer(id, contact, status, None)
                .await?
                .is_some_and(|e| !e.guests.iter().any(|g| g.contact_id == contact))
            {
                notes.push(format!("{contact} is not a guest"));
            }
        }
        let a = self
            .activity(id)
            .await?
            .ok_or_else(|| Error::not_found(format!("event {id}")))?;
        self.activity_event(&a, "changed");
        Ok((a, notes))
    }

    /// Deletes an event and its activity.
    pub async fn delete_event(&self, id: ActivityId) -> Result<bool> {
        let Some(a) = self.activity(id).await? else {
            return Ok(false);
        };
        if !a.is_event() {
            return Err(Error::not_found(format!("event {id}")));
        }
        let gone = self
            .inner
            .db
            .call(move |c| oshi_store::activities::delete(c, &id))
            .await?;
        self.load_activities().await?;
        if gone {
            self.activity_event(&a, "deleted");
            tracing::info!(event = %id, title = %a.title, "event deleted");
        }
        Ok(gone)
    }
}
