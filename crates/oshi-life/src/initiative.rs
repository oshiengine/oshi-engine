use chrono::{DateTime, Duration, Timelike, Utc};
use oshi_core::emotion::{Emotion, EmotionState, Relationship};
use serde::{Deserialize, Serialize};

use crate::LifeSim;
use crate::activity::Activity;
use crate::presence::unit;
use crate::tz::prev_day;

/// Everything the initiative check needs for one user at one tick.
#[derive(Debug, Clone)]
pub struct InitiativeContext {
    pub now: DateTime<Utc>,
    /// The user's time zone, when known. Quiet hours fall back to hers.
    pub user_timezone: Option<chrono_tz::Tz>,
    pub relationship: Relationship,
    pub emotion: EmotionState,
    pub last_interaction: Option<DateTime<Utc>>,
    pub last_initiative: Option<DateTime<Utc>>,
    pub initiatives_today: u32,
    /// Time since the previous check.
    pub tick: Duration,
    /// Uniform in `[0, 1)` from the caller.
    pub roll: f64,
}

/// Why she writes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InitiativeReason {
    GoodMorning,
    GoodNight,
    MissYou,
    ShareSomething,
    FollowUp,
    Bored,
    /// Something in their calendar just ended; she asks how it went.
    CalendarFollowUp,
    /// Novel mode: they walked in where she is without a word.
    WalkedIn,
    /// She invites them to an event of hers.
    EventInvite,
    /// An event of hers is coming up and she talks about it.
    EventBefore,
    /// An event of hers just ended and she tells them how it went.
    EventAfter,
}

impl InitiativeReason {
    pub fn as_str(self) -> &'static str {
        match self {
            InitiativeReason::GoodMorning => "good_morning",
            InitiativeReason::GoodNight => "good_night",
            InitiativeReason::MissYou => "miss_you",
            InitiativeReason::ShareSomething => "share_something",
            InitiativeReason::FollowUp => "follow_up",
            InitiativeReason::Bored => "bored",
            InitiativeReason::CalendarFollowUp => "calendar_follow_up",
            InitiativeReason::WalkedIn => "walked_in",
            InitiativeReason::EventInvite => "event_invite",
            InitiativeReason::EventBefore => "event_before",
            InitiativeReason::EventAfter => "event_after",
        }
    }

    /// Initiatives about one of her events.
    pub fn is_event(self) -> bool {
        matches!(
            self,
            InitiativeReason::EventInvite
                | InitiativeReason::EventBefore
                | InitiativeReason::EventAfter
        )
    }

    /// Short instruction for the model writing the message.
    pub fn hint(self) -> &'static str {
        match self {
            InitiativeReason::GoodMorning => "You just woke up and want to say good morning.",
            InitiativeReason::GoodNight => "You are about to go to bed and want to say good night.",
            InitiativeReason::MissYou => {
                "You haven't talked in a while and you miss them a little."
            }
            InitiativeReason::ShareSomething => {
                "Something from your day came to mind and you want to share it."
            }
            InitiativeReason::FollowUp => {
                "You are still thinking about your last conversation and want to follow up on it."
            }
            InitiativeReason::Bored => "You are bored and feel like chatting.",
            InitiativeReason::CalendarFollowUp => {
                "Something they had planned just ended, and you want to ask how it went."
            }
            InitiativeReason::WalkedIn => "They just walked in where you are.",
            InitiativeReason::EventInvite => "You are planning something and want to invite them.",
            InitiativeReason::EventBefore => {
                "Something you planned is coming up and it is on your mind."
            }
            InitiativeReason::EventAfter => {
                "Something you did just ended and you want to tell them about it."
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum InitiativeDecision {
    Wait,
    Send {
        reason: InitiativeReason,
        probability: f64,
    },
}

impl LifeSim {
    /// Rate per hour at which she writes first:
    ///
    /// `0.15 × (0.3 + 1.4·affection) × (0.5 + sociability) × (1 + 2·loneliness)
    /// × (1 + boredom) × (1 − e^(−hours_since_contact/8)) × availability`
    ///
    /// It is zero when initiative is disabled, the daily maximum is reached,
    /// the last initiative or the last interaction is within
    /// `min_initiative_gap_minutes`, or it is quiet hours in the user's time
    /// zone. Without any past interaction, hours since contact count as 48.
    pub fn hazard_per_hour(&self, ctx: &InitiativeContext) -> f64 {
        if !self.cfg.initiative || ctx.initiatives_today >= self.cfg.max_initiatives_per_day {
            return 0.0;
        }
        let gap = Duration::minutes(self.cfg.min_initiative_gap_minutes.min(10_000_000) as i64);
        let recent = |t: Option<DateTime<Utc>>| t.is_some_and(|t| ctx.now - t < gap);
        if recent(ctx.last_initiative) || recent(ctx.last_interaction) {
            return 0.0;
        }
        if self.in_quiet_hours(ctx) {
            return 0.0;
        }
        let block = self.block_at(ctx.now);
        let affection = unit(ctx.relationship.affection as f64, 0.3);
        let soc = unit(self.profile.sociability as f64, 0.5);
        let lonely = unit(ctx.emotion.get(Emotion::Loneliness) as f64, 0.0);
        let bored = unit(ctx.emotion.get(Emotion::Boredom) as f64, 0.0);
        let hours = hours_since(ctx.last_interaction, ctx.now).unwrap_or(48.0);
        let lambda = 0.15
            * (0.3 + 1.4 * affection)
            * (0.5 + soc)
            * (1.0 + 2.0 * lonely)
            * (1.0 + bored)
            * (1.0 - (-hours / 8.0).exp())
            * unit(block.availability as f64, 0.0);
        if lambda.is_finite() {
            lambda.max(0.0)
        } else {
            0.0
        }
    }

    /// Decides whether to write first during this tick:
    /// `p = 1 − e^(−λ·tick_hours)`, send when `roll < p`.
    ///
    /// The reason is picked in order: good morning (within an hour after
    /// her morning routine, affection above 0.55), good night (while winding
    /// down, affection above 0.55), bored (boredom above 0.5), miss you
    /// (loneliness above 0.4 or more than a day since contact), follow up
    /// (last contact under 12 hours ago), otherwise share something.
    pub fn initiative(&self, ctx: &InitiativeContext) -> InitiativeDecision {
        let lambda = self.hazard_per_hour(ctx);
        let tick_h = ctx.tick.num_milliseconds().max(0) as f64 / 3_600_000.0;
        let p = 1.0 - (-lambda * tick_h).exp();
        if !(p > 0.0 && ctx.roll < p) {
            return InitiativeDecision::Wait;
        }
        InitiativeDecision::Send {
            reason: self.pick_reason(ctx),
            probability: p,
        }
    }

    fn pick_reason(&self, ctx: &InitiativeContext) -> InitiativeReason {
        let affection = ctx.relationship.affection;
        if affection > 0.55 && self.just_woke(ctx.now) {
            return InitiativeReason::GoodMorning;
        }
        if affection > 0.55 && self.block_at(ctx.now).activity == Activity::WindDown {
            return InitiativeReason::GoodNight;
        }
        if ctx.emotion.get(Emotion::Boredom) > 0.5 {
            return InitiativeReason::Bored;
        }
        let hours = hours_since(ctx.last_interaction, ctx.now);
        if ctx.emotion.get(Emotion::Loneliness) > 0.4 || hours.is_some_and(|h| h > 24.0) {
            return InitiativeReason::MissYou;
        }
        if hours.is_some_and(|h| h < 12.0) {
            return InitiativeReason::FollowUp;
        }
        InitiativeReason::ShareSomething
    }

    /// Whether she may ask now about something in their calendar. The same
    /// limits as writing first apply (initiative on, daily maximum, quiet
    /// hours, the gap after the last message either way), and she must be
    /// able to look at her phone. Unlike other initiatives there is no roll:
    /// the event is the reason.
    pub fn may_follow_up(&self, ctx: &InitiativeContext) -> bool {
        if !self.cfg.initiative || ctx.initiatives_today >= self.cfg.max_initiatives_per_day {
            return false;
        }
        let gap = Duration::minutes(self.cfg.min_initiative_gap_minutes.min(10_000_000) as i64);
        let recent = |t: Option<DateTime<Utc>>| t.is_some_and(|t| ctx.now - t < gap);
        if recent(ctx.last_initiative) || recent(ctx.last_interaction) || self.in_quiet_hours(ctx) {
            return false;
        }
        self.block_at(ctx.now).availability > 0.25
    }

    /// Whether she may greet someone who walked in where she is, in novel
    /// mode. Initiative must be on, the daily maximum not reached, the last
    /// initiative for them at least `min_initiative_gap_minutes` ago, and
    /// it must not be quiet hours for them. A recent message does not
    /// count against it, and her phone does not matter: they are there.
    pub fn may_greet(&self, ctx: &InitiativeContext) -> bool {
        if !self.cfg.initiative || ctx.initiatives_today >= self.cfg.max_initiatives_per_day {
            return false;
        }
        let gap = Duration::minutes(self.cfg.min_initiative_gap_minutes.min(10_000_000) as i64);
        if ctx.last_initiative.is_some_and(|t| ctx.now - t < gap) {
            return false;
        }
        !self.in_quiet_hours(ctx)
    }

    /// During her morning routine or up to an hour after it.
    fn just_woke(&self, now: DateTime<Utc>) -> bool {
        let today = now.with_timezone(&self.tz).date_naive();
        [prev_day(today), today].into_iter().any(|d| {
            self.day_plan(d).blocks.iter().any(|b| {
                b.activity == Activity::MorningRoutine
                    && b.start <= now
                    && now < b.end + Duration::minutes(60)
            })
        })
    }

    fn in_quiet_hours(&self, ctx: &InitiativeContext) -> bool {
        let tz = ctx.user_timezone.unwrap_or(self.tz);
        let hour = ctx.now.with_timezone(&tz).hour() as u8;
        let (start, end) = self.cfg.user_quiet_hours;
        if start == end {
            return false;
        }
        if start < end {
            (start..end).contains(&hour)
        } else {
            hour >= start || hour < end
        }
    }
}

fn hours_since(t: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Option<f64> {
    t.map(|t| ((now - t).num_milliseconds() as f64 / 3_600_000.0).max(0.0))
}
