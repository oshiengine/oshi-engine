//! Her own events: now and then she plans something of her own, like
//! karaoke with friends or a museum on Sunday. This module decides on which
//! days she does, at what time of the day she decides, and which stretches
//! of the coming days are free for it. The engine asks the model for the
//! event itself and keeps it as one of her activities.
//!
//! The roll is the same for a seed and a date. Her mood is not, so it only
//! scales the chance: the uniform draw comes from the seed and the date.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use oshi_core::emotion::{Emotion, EmotionState};
use oshi_core::rng::SplitMix64;
use serde::{Deserialize, Serialize};

use crate::LifeSim;
use crate::activity::Activity;
use crate::presence::unit;
use crate::tz::{local_minutes, next_day};

/// What kind of event it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Social,
    Family,
    Hobby,
    Errand,
    Appointment,
    Culture,
    Sport,
    Trip,
}

impl EventKind {
    pub const ALL: [EventKind; 8] = [
        EventKind::Social,
        EventKind::Family,
        EventKind::Hobby,
        EventKind::Errand,
        EventKind::Appointment,
        EventKind::Culture,
        EventKind::Sport,
        EventKind::Trip,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::Social => "social",
            EventKind::Family => "family",
            EventKind::Hobby => "hobby",
            EventKind::Errand => "errand",
            EventKind::Appointment => "appointment",
            EventKind::Culture => "culture",
            EventKind::Sport => "sport",
            EventKind::Trip => "trip",
        }
    }

    /// A kind from a word, the kinds themselves or a common word for one.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_lowercase();
        if let Some(k) = Self::ALL.into_iter().find(|k| k.as_str() == s) {
            return Some(k);
        }
        Some(match s.as_str() {
            "friends" | "party" | "dinner" | "drinks" | "date" | "meal" | "outing" => {
                EventKind::Social
            }
            "relatives" | "parents" => EventKind::Family,
            "class" | "workshop" | "course" | "craft" => EventKind::Hobby,
            "errands" | "shopping" | "chores" => EventKind::Errand,
            "doctor" | "dentist" | "haircut" | "visit" => EventKind::Appointment,
            "museum" | "concert" | "cinema" | "film" | "movie" | "theatre" | "theater"
            | "exhibition" | "show" | "art" | "music" => EventKind::Culture,
            "sports" | "match" | "game" | "hike" | "run" | "gym" | "exercise" => EventKind::Sport,
            "day trip" | "excursion" | "travel" | "journey" => EventKind::Trip,
            _ => return None,
        })
    }

    /// The activity it is in her day.
    pub fn activity(self) -> Activity {
        match self {
            EventKind::Social | EventKind::Family => Activity::Social,
            EventKind::Hobby => Activity::Hobby,
            EventKind::Errand | EventKind::Appointment => Activity::Errand,
            EventKind::Culture | EventKind::Trip => Activity::Outing,
            EventKind::Sport => Activity::Exercise,
        }
    }

    /// Whether she may invite people. Errands and appointments are hers.
    pub fn with_people(self) -> bool {
        !matches!(self, EventKind::Errand | EventKind::Appointment)
    }

    /// A usual length in minutes, without the trips.
    pub fn typical_minutes(self) -> u32 {
        match self {
            EventKind::Social => 150,
            EventKind::Family => 180,
            EventKind::Hobby => 120,
            EventKind::Errand => 60,
            EventKind::Appointment => 45,
            EventKind::Culture => 150,
            EventKind::Sport => 120,
            EventKind::Trip => 360,
        }
    }
}

/// How full her coming week is, for [`LifeSim::event_roll`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EventLoad {
    /// Her activities and events in the seven days from the date.
    pub planned: u32,
    /// Events she planned in the seven days up to the date.
    pub recent: u32,
    /// From [`LifeSim::event_mood`]; 1 is neutral.
    pub mood: f64,
}

impl Default for EventLoad {
    fn default() -> Self {
        Self {
            planned: 0,
            recent: 0,
            mood: 1.0,
        }
    }
}

/// Whether she plans an event on a day, and when she decides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventRoll {
    pub date: NaiveDate,
    /// When she decides. From the seed and the date alone.
    pub at: DateTime<Utc>,
    /// The chance of an event that day, with the load and the mood.
    pub chance: f64,
    /// Uniform in `[0, 1)`, from the seed and the date.
    pub draw: f64,
    /// She plans one.
    pub plan: bool,
    /// The weekly cap held it back.
    pub capped: bool,
}

/// A free stretch of her coming days.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeSlot {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

impl FreeSlot {
    pub fn minutes(&self) -> i64 {
        (self.end - self.start).num_minutes()
    }

    pub fn contains(&self, start: DateTime<Utc>, end: DateTime<Utc>) -> bool {
        self.start <= start && end <= self.end
    }
}

/// Plan blocks an event may take: what the generator filled in.
const FREE_KINDS: [Activity; 9] = [
    Activity::Free,
    Activity::Hobby,
    Activity::Social,
    Activity::Outing,
    Activity::Chores,
    Activity::Exercise,
    Activity::Meal,
    Activity::Errand,
    Activity::WindDown,
];

/// Local hours events may fall in, as minutes after midnight.
const DAY_FROM: i32 = 8 * 60;
const DAY_TO: i32 = 23 * 60 + 30;

impl LifeSim {
    /// Events a day before the load and the mood:
    /// `events_per_week / 7 × (0.2 + 1.8 × sociability)`. At sociability
    /// 0.5 that is `events_per_week` a week.
    pub fn event_rate(&self) -> f64 {
        let per_week = f64::from(self.cfg.events_per_week);
        let per_week = if per_week.is_finite() {
            per_week.clamp(0.0, 14.0)
        } else {
            0.0
        };
        let soc = unit(self.profile.sociability as f64, 0.5);
        per_week / 7.0 * (0.2 + 1.8 * soc)
    }

    /// Share of her waking time in the seven days from `date` that the
    /// blocks of her week (or her occupation) take, from 0 to 1.
    pub fn fixed_share(&self, date: NaiveDate) -> f64 {
        let (mut fixed, mut awake) = (0i64, 0i64);
        let mut d = date;
        for _ in 0..7 {
            for b in self.base_plan(d).blocks {
                if b.activity == Activity::Sleep {
                    continue;
                }
                let m = (b.end - b.start).num_minutes().max(0);
                awake += m;
                if b.fixed.is_some() {
                    fixed += m;
                }
            }
            d = next_day(d);
        }
        if awake == 0 {
            0.0
        } else {
            fixed as f64 / awake as f64
        }
    }

    /// Whether she plans an event of her own on `date`.
    ///
    /// `chance = rate × busy × mood`, at most 0.9, with `rate` from
    /// [`Self::event_rate`] and `busy = (1.15 − 0.6 × fixed share) /
    /// (1 + 0.2 × planned)`. She plans one when the draw is under the
    /// chance, events are on, and fewer than `max_events_per_week` were
    /// planned in the seven days before. The draw and the time she decides
    /// come from `(seed, "event", date)`; the time falls in the day
    /// between 10:00 and 22:00 where she can look at her phone.
    pub fn event_roll(&self, date: NaiveDate, load: &EventLoad) -> EventRoll {
        let d = date.to_string();
        let mut rng =
            SplitMix64::from_parts(&[&self.profile.seed.to_le_bytes(), b"event", d.as_bytes()]);
        let draw = rng.next_f64();
        let at = self.decide_at(date, &mut rng);
        let busy = ((1.15 - 0.6 * self.fixed_share(date)) / (1.0 + 0.2 * load.planned as f64))
            .clamp(0.1, 1.2);
        let mood = if load.mood.is_finite() {
            load.mood.clamp(0.3, 1.8)
        } else {
            1.0
        };
        let chance = (self.event_rate() * busy * mood).clamp(0.0, 0.9);
        let capped = load.recent >= self.cfg.max_events_per_week;
        EventRoll {
            date,
            at,
            chance,
            draw,
            plan: self.cfg.events && !capped && draw < chance,
            capped,
        }
    }

    /// A moment of `date` when she has her phone at hand, 10:00 to 22:00.
    fn decide_at(&self, date: NaiveDate, rng: &mut SplitMix64) -> DateTime<Utc> {
        let w0 = local_minutes(self.tz, date, 10 * 60);
        let w1 = local_minutes(self.tz, date, 22 * 60);
        let spans: Vec<(DateTime<Utc>, DateTime<Utc>)> = self
            .base_plan(date)
            .blocks
            .iter()
            .filter(|b| b.activity != Activity::Sleep && b.availability >= 0.5)
            .map(|b| (b.start.max(w0), b.end.min(w1)))
            .filter(|(s, e)| e > s)
            .collect();
        let weights: Vec<f64> = spans
            .iter()
            .map(|(s, e)| (*e - *s).num_minutes() as f64)
            .collect();
        match rng.weighted(&weights) {
            Some(i) => {
                let (s, e) = spans[i];
                let m = (e - s).num_minutes();
                s + Duration::minutes(rng.range_i64(0, (m - 1).max(0)))
            }
            None => local_minutes(self.tz, date, 18 * 60),
        }
    }

    /// How her mood moves the chance of planning something: joy,
    /// excitement, boredom and loneliness raise it, sadness, stress and low
    /// energy lower it. From 0.4 to 1.6, 1 when she is calm.
    pub fn event_mood(e: &EmotionState) -> f64 {
        let g = |x: Emotion| unit(e.get(x) as f64, 0.0);
        let tired = (0.5 - unit(e.energy as f64, 0.7)).max(0.0) * 2.0;
        let m = 1.0
            + 0.5 * (g(Emotion::Joy) - 0.3)
            + 0.4 * g(Emotion::Excitement)
            + 0.3 * g(Emotion::Boredom)
            + 0.3 * g(Emotion::Loneliness)
            - 0.5 * g(Emotion::Sadness)
            - 0.4 * g(Emotion::Stress)
            - 0.3 * tired;
        m.clamp(0.4, 1.6)
    }

    /// Stretches between `from` and `to` that nothing set takes: no block
    /// of her week, none of her activities, no sleep, work, study, commute
    /// or getting ready. Only what the generator filled in, between 08:00
    /// and 23:30 local, `min_minutes` long or more, soonest first.
    pub fn free_slots(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        min_minutes: i64,
    ) -> Vec<FreeSlot> {
        let mut out = Vec::new();
        if to <= from {
            return out;
        }
        let last = to.with_timezone(&self.tz).date_naive();
        let mut d = from.with_timezone(&self.tz).date_naive();
        let keep = |out: &mut Vec<FreeSlot>, s: Option<FreeSlot>| {
            if let Some(s) = s.filter(|s| s.minutes() >= min_minutes) {
                out.push(s);
            }
        };
        loop {
            let w0 = local_minutes(self.tz, d, DAY_FROM).max(from);
            let w1 = local_minutes(self.tz, d, DAY_TO).min(to);
            let mut cur: Option<FreeSlot> = None;
            for b in self.day_plan(d).blocks {
                let free =
                    b.planned.is_none() && b.fixed.is_none() && FREE_KINDS.contains(&b.activity);
                let (s, e) = (b.start.max(w0), b.end.min(w1));
                if !free || e <= s {
                    keep(&mut out, cur.take());
                    continue;
                }
                match cur.as_mut() {
                    Some(c) if c.end == s => c.end = e,
                    _ => {
                        keep(&mut out, cur.take());
                        cur = Some(FreeSlot { start: s, end: e });
                    }
                }
            }
            keep(&mut out, cur);
            if d >= last {
                break;
            }
            d = next_day(d);
        }
        out
    }
}
