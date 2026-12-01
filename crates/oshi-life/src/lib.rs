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
//! Availability, how reachable she is by phone: sleep 0, work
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

mod activity;
mod describe;
mod initiative;
mod plan;
mod presence;
mod season;
mod tz;
mod window;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use oshi_core::character::CharacterProfile;
use oshi_core::config::LifeConfig;

pub use activity::{Activity, Block, DayPlan};
pub use initiative::{InitiativeContext, InitiativeDecision, InitiativeReason};
pub use presence::{OnlineWindow, PresenceState, acceptance};
pub use season::{Season, season};
pub use window::PickUp;

/// Life simulation for one character.
#[derive(Debug, Clone)]
pub struct LifeSim {
    profile: CharacterProfile,
    cfg: LifeConfig,
    tz: chrono_tz::Tz,
}

impl LifeSim {
    pub fn new(profile: CharacterProfile, cfg: LifeConfig) -> Self {
        let tz = profile.tz();
        Self { profile, cfg, tz }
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
        plan::Planner::new(&self.profile).day_plan(date)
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
        }
    }

    /// Whether `platform` ignores presence (listed in `always_online`).
    pub fn always_online(&self, platform: &str) -> bool {
        self.is_always_online(platform)
    }
}
