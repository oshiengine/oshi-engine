//! Simulated life: schedule, presence and initiative.
//!
//! The character gets a daily routine that depends on her profile and the
//! date, and nothing else. Same seed, same profile, same date: same plan.
//! Every function takes the time as a parameter, so a whole week can be
//! simulated in a loop.
//!
//! # Day plan
//!
//! Each local day is planned in wall-clock minutes and converted to UTC at
//! the end, so DST days have 23 or 25 hours and the blocks still run from
//! local midnight to the next local midnight. Ambiguous local times take the
//! earlier instant; times inside a spring-forward gap move one hour ahead.
//! Random draws come from [`SplitMix64`](oshi_core::rng::SplitMix64) streams
//! seeded with `(seed, tag, date)`, one stream each for work, sleep and the
//! rest of the day, so changing one part does not reshuffle the others.
//!
//! - **Her week.** With `character.week` set, its blocks are placed
//!   first: each on the dates its rule gives, with its own jitter and skip
//!   roll from a `(seed, block id, date)` stream. Where blocks overlap, a
//!   one-day block beats a date range, which beats the rest; between
//!   equals the later one in the list wins. A sleep block that crosses
//!   midnight or starts before noon sets that night. The generator then
//!   fills what is left as below, leaving out exercise, hobbies, chores
//!   and evenings out on days a block already covers them. A day is a
//!   work day when its work and study blocks add up to three hours. Without
//!   a week the occupation drives the day, as described next, and its
//!   stretches carry the ids of the blocks it stands for.
//! - **Day type.** Dec 24-26, Dec 31 and Jan 1 are holidays. Days outside
//!   `occupation.work_days` are free, and a work day has a 3% chance of
//!   being a day off. Unemployed characters have no work days.
//! - **Work.** Office: commute, work with a 30-60 min lunch break around
//!   12:30, commute back. Remote: the same at home, no commute. Student:
//!   classes until about 13:00, lunch at the canteen, then lectures, the
//!   library or study at home. Shift: morning (6-14), afternoon (14-22) or
//!   night (22-6) shift, rotating by ISO week, with a break in the middle.
//!   Freelance and creative: 2-4 blocks totalling 4-7 hours, starting about
//!   90 minutes after her usual wake time.
//! - **Sleep.** Wake time by chronotype on work days (early 6:30,
//!   intermediate 7:30, night 9:30), never later than the time she must
//!   leave minus a 30-60 min routine. Free days sleep in 1-2 hours, half an
//!   hour more in summer and on Jan 1 even more. Sleep length by age (under
//!   18: 9h, 18-25: 8h, 26-64: 7.5h, 65+: 7h) with normal jitter, sd 20 min.
//!   Bedtime is the next wake time minus the next sleep length, so night
//!   owls often go to bed after midnight. After a night shift she sleeps
//!   until the afternoon, and before the first night shift of a run she
//!   naps.
//! - **Rest of the day.** A morning routine after waking and 30-60 min of
//!   winding down before bed. Lunch on free days, dinner around 19:00-20:30
//!   (later after a late shift). Social plans are likely on Friday and the
//!   weekend, scale with sociability, are 30% more likely in summer and 30%
//!   less likely and shorter in winter. Exercise on about 30% of days,
//!   hobbies from `profile.hobbies` (labelled with the hobby), chores now
//!   and then. Anything left is free time.
//!
//! Availability, how reachable she is by phone: a block of her week its
//! own `phone`; otherwise sleep 0, work
//! `occupation.phone_at_work` (remote at least 0.45), commute 0.5, meal 0.4,
//! free 0.9, hobby 0.6, social 0.3, exercise 0.1, chores 0.5, winding down
//! 0.8, morning routine 0.3, study 0.3.
//!
//! # Presence and initiative
//!
//! [`LifeSim::online_windows`] samples phone sessions inside each block,
//! [`LifeSim::presence`] gates them by mood, [`LifeSim::reply_delay`]
//! decides how long a message waits, [`LifeSim::pick_up`] how long she
//! stays at the phone once she answers (an availability window, one
//! message, or "busy, later" with [`LifeSim::check_back_at`]), and
//! [`LifeSim::initiative`] decides when she writes first. The formulas are
//! on each method.
//!
//! # Her own events
//!
//! [`LifeSim::event_roll`] decides on which days she plans an event of her
//! own and when in the day she decides, [`LifeSim::free_slots`] which
//! stretches of the coming days are free for one (`events.rs`).

mod activity;
mod describe;
pub mod events;
mod initiative;
mod plan;
pub mod planned;
mod presence;
mod season;
mod tz;
mod window;

use std::sync::Arc;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use oshi_core::character::CharacterProfile;
use oshi_core::config::LifeConfig;
use oshi_core::ids::ActivityId;
use oshi_core::week::WeekBlock;

pub use activity::{Activity, Block, DayPlan, FixedRef, PlannedRef};
pub use events::{EventKind, EventLoad, EventRoll, FreeSlot};
pub use initiative::{InitiativeContext, InitiativeDecision, InitiativeReason};
pub use planned::{
    ActivityPlace, ActivityStatus, Companion, DecidedBy, Decider, Draft, Leg, Part,
    PlannedActivity, Step,
};
pub use presence::{OnlineWindow, PresenceState, acceptance};
pub use season::{Season, season};
pub use window::PickUp;

/// What became of one block of her week on one date.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BlockOn {
    pub id: String,
    /// Where it landed, commute included, or where it would have been.
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// Her skip roll left it out that day.
    pub skipped: bool,
    /// A holiday left it out.
    pub holiday: bool,
    /// Blocks that won some of its time where they overlap.
    pub lost_to: Vec<String>,
}

/// Life simulation for one character.
#[derive(Debug, Clone)]
pub struct LifeSim {
    profile: CharacterProfile,
    cfg: LifeConfig,
    tz: chrono_tz::Tz,
    /// Her activities, which take the place of the plan while they last.
    activities: Arc<Vec<PlannedActivity>>,
}

impl LifeSim {
    pub fn new(profile: CharacterProfile, cfg: LifeConfig) -> Self {
        let tz = profile.tz();
        Self {
            profile,
            cfg,
            tz,
            activities: Arc::default(),
        }
    }

    /// The same simulation with these activities over her plan.
    pub fn with_activities(mut self, list: Arc<Vec<PlannedActivity>>) -> Self {
        self.activities = list;
        self
    }

    /// Activities she has, cancelled ones included.
    pub fn activities(&self) -> &[PlannedActivity] {
        &self.activities
    }

    pub fn shared_activities(&self) -> Arc<Vec<PlannedActivity>> {
        self.activities.clone()
    }

    pub fn activity(&self, id: &ActivityId) -> Option<&PlannedActivity> {
        self.activities.iter().find(|a| &a.id == id)
    }

    /// The activity running at `t`.
    pub fn activity_at(&self, t: DateTime<Utc>) -> Option<&PlannedActivity> {
        self.activities
            .iter()
            .filter(|a| a.counts() && a.contains(t))
            .min_by_key(|a| a.start)
    }

    /// Activities that start after `t` and before `until`, soonest first.
    pub fn upcoming(&self, t: DateTime<Utc>, until: DateTime<Utc>) -> Vec<&PlannedActivity> {
        let mut out: Vec<&PlannedActivity> = self
            .activities
            .iter()
            .filter(|a| a.counts() && a.start > t && a.start < until)
            .collect();
        out.sort_by_key(|a| a.start);
        out
    }

    /// How reachable she is during `activity` of her plan, from her profile.
    pub fn availability_of(&self, activity: Activity) -> f32 {
        plan::Planner::new(&self.profile).availability(activity)
    }

    pub fn profile(&self) -> &CharacterProfile {
        &self.profile
    }

    pub fn config(&self) -> &LifeConfig {
        &self.cfg
    }

    /// Her time zone; UTC when the profile's name does not parse.
    pub fn timezone(&self) -> chrono_tz::Tz {
        self.tz
    }

    /// The plan for one local date, covering local midnight to the next
    /// local midnight with contiguous blocks.
    pub fn day_plan(&self, date: NaiveDate) -> DayPlan {
        let planner = plan::Planner::new(&self.profile);
        let mut p = planner.day_plan(date);
        if !self.activities.is_empty() {
            planned::overlay(&mut p, &self.activities, &|a| planner.availability(a));
        }
        p
    }

    /// The plan alone for one date, without her activities.
    pub fn base_plan(&self, date: NaiveDate) -> DayPlan {
        plan::Planner::new(&self.profile).day_plan(date)
    }

    /// Her week: the blocks the owner set, or the ones her occupation
    /// stands for. `today` places the rotation of shift work.
    pub fn week(&self, today: NaiveDate) -> Vec<WeekBlock> {
        self.profile.effective_week(today)
    }

    /// One block of her saved week.
    pub fn week_block(&self, id: &str) -> Option<&WeekBlock> {
        self.profile.week.as_ref()?.iter().find(|b| b.id == id)
    }

    /// What became of each block of her saved week that falls on `date`:
    /// where it landed after the jitter, whether the skip roll or a
    /// holiday left it out, and which blocks took some of its time. Empty
    /// without a saved week.
    pub fn week_on(&self, date: NaiveDate) -> Vec<BlockOn> {
        let Some(week) = self.profile.week.as_ref() else {
            return Vec::new();
        };
        let at = |m: i32| tz::local_minutes(self.tz, date, m);
        plan::Planner::new(&self.profile)
            .week_report(date)
            .into_iter()
            .filter_map(|r| {
                let b = week.get(r.index)?;
                Some(BlockOn {
                    id: b.id.clone(),
                    start: at(r.start),
                    end: at(r.end),
                    skipped: r.skipped,
                    holiday: r.holiday,
                    lost_to: r
                        .lost_to
                        .iter()
                        .filter_map(|i| week.get(*i).map(|w| w.id.clone()))
                        .collect(),
                })
            })
            .collect()
    }

    /// The block containing `t`, looked up in the plan of her local date.
    pub fn block_at(&self, t: DateTime<Utc>) -> Block {
        let local = t.with_timezone(&self.tz).date_naive();
        for d in [local, tz::prev_day(local), tz::next_day(local)] {
            if let Some(b) = self.day_plan(d).block_at(t) {
                return b.clone();
            }
        }
        Block {
            start: t,
            end: t + Duration::hours(1),
            activity: Activity::Free,
            label: "relaxing at home".into(),
            availability: Activity::Free.base_availability(),
            planned: None,
            fixed: None,
        }
    }

    /// Whether `platform` ignores presence (listed in `always_online`).
    pub fn always_online(&self, platform: &str) -> bool {
        self.is_always_online(platform)
    }
}
