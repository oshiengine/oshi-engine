use chrono::{DateTime, Duration, Utc};
use oshi_core::emotion::{Emotion, EmotionState, Relationship};
use oshi_core::rng::SplitMix64;
use serde::{Deserialize, Serialize};

use crate::LifeSim;
use crate::activity::{Activity, Block};
use crate::presence::{minutes_f, session_end_reason, transition_reason, unit};

/// Below this she only has time to say she is busy.
const BUSY_BELOW: f64 = 0.2;
/// From here on she has time for a conversation.
const WINDOW_FROM: f64 = 0.42;
/// Blocks at least this reachable keep a window open; check-backs land in them.
const FREE_ENOUGH: f32 = 0.4;
/// How far the roll moves the effective availability, in total.
const JITTER: f64 = 0.3;
const MAX_WINDOW_MIN: f64 = 360.0;
/// A window shorter than this is one message.
const MIN_WINDOW_MIN: i64 = 2;
/// She says "later", so she does not come back sooner than this.
const CHECK_BACK_AFTER_MIN: i64 = 20;

/// What happens once she picks up the phone to answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PickUp {
    /// She stays at the phone until `until`. `reason` is why she puts it
    /// down then, e.g. "work starts".
    Window {
        until: DateTime<Utc>,
        reason: String,
    },
    /// One quick answer, then the phone goes back down.
    OneMessage,
    /// Only time to say she is busy. She writes back at `check_back`.
    Busy { check_back: DateTime<Utc> },
}

impl PickUp {
    pub fn until(&self) -> Option<DateTime<Utc>> {
        match self {
            PickUp::Window { until, .. } => Some(*until),
            _ => None,
        }
    }
}

impl LifeSim {
    /// How free she is for this person at `t`, `0..=1`.
    ///
    /// The block's availability times a mood factor `clamp(1 + 0.3*loneliness
    /// + 0.2*boredom + 0.2*excitement - 0.3*stress - 0.2*sadness, 0.5, 1.4)`,
    /// 0.8 when her energy is below 0.3, and a liking factor
    /// `clamp(0.7 + 0.5*affection + 0.2*priority_bias - 0.4*irritation, 0.4, 1.3)`.
    pub fn effective_availability(
        &self,
        t: DateTime<Utc>,
        rel: &Relationship,
        mood: &EmotionState,
    ) -> f64 {
        effective(&self.block_at(t), rel, mood)
    }

    /// What she does after picking up the phone on `platform` at `t`, to
    /// answer someone or, with `writing_first`, to start a conversation.
    /// Deterministic for a given `seed`.
    ///
    /// `x` is [`effective_availability`](Self::effective_availability) moved
    /// by up to ±0.15 at random:
    ///
    /// - asleep (a notification woke her): one message;
    /// - `x < 0.2`: she says she is busy and checks back at
    ///   [`check_back_at`](Self::check_back_at);
    /// - `x < 0.42`: one message;
    /// - otherwise a window with a log-normal length around
    ///   `8 + 172 * q^1.5` minutes, `q = (x - 0.42) / 0.58`, so from a few
    ///   minutes up to three hours or more, at most six. A block of her
    ///   week scales the median (short 0.4, long 2). It ends early where
    ///   the day gets busy: at sleep or at a block less reachable than 0.4.
    ///
    /// Writing first, she always stays a little: 5 to 15 minutes when the
    /// rules above give less. When her plan already has her online, the
    /// window lasts at least until that online stretch ends.
    pub fn pick_up(
        &self,
        t: DateTime<Utc>,
        platform: &str,
        rel: &Relationship,
        mood: &EmotionState,
        writing_first: bool,
        seed: u64,
    ) -> PickUp {
        let mut rng = SplitMix64::from_parts(&[
            &self.profile.seed.to_le_bytes(),
            b"pick_up",
            &seed.to_le_bytes(),
        ]);
        let block = self.block_at(t);
        let x = effective(&block, rel, mood) + JITTER * (rng.next_f64() - 0.5);
        let mut pick = if block.activity == Activity::Sleep {
            PickUp::OneMessage
        } else if x < BUSY_BELOW {
            PickUp::Busy {
                check_back: self.check_back_at(t, rng.next_u64()),
            }
        } else if x < WINDOW_FROM {
            PickUp::OneMessage
        } else {
            let q = ((x - WINDOW_FROM) / (1.0 - WINDOW_FROM)).clamp(0.0, 1.0);
            // A block of her week can make windows shorter or longer.
            let scale = block.fixed.as_ref().map_or(1.0, |f| f.window.factor());
            let median = (8.0 + 172.0 * q.powf(1.5)) * scale;
            let len = rng.lognormal(median, 0.45).clamp(4.0, MAX_WINDOW_MIN);
            self.window_until(t, t + minutes_f(len))
        };
        if writing_first && pick.until().is_none() {
            let len = rng.range_f64(5.0, 15.0);
            pick = self.window_until(t, t + minutes_f(len));
        }
        // Already on the phone by her plan: at least until that ends.
        if let Some((until, reason)) = self.next_offline(t, platform, mood)
            && pick.until().is_none_or(|u| u < until)
        {
            pick = PickUp::Window { until, reason };
        }
        pick
    }

    /// When she writes back after saying she is busy at `t`: a few minutes
    /// into the first stretch, at least 20 minutes later, where she is
    /// awake and at least 0.4 reachable. Three hours later when the next
    /// two days have none.
    pub fn check_back_at(&self, t: DateTime<Utc>, seed: u64) -> DateTime<Utc> {
        let mut rng = SplitMix64::from_parts(&[
            &self.profile.seed.to_le_bytes(),
            b"check_back",
            &seed.to_le_bytes(),
        ]);
        let earliest = t + Duration::minutes(CHECK_BACK_AFTER_MIN);
        let mut b = self.block_at(earliest);
        for _ in 0..48 {
            if b.activity != Activity::Sleep && b.availability >= FREE_ENOUGH {
                let from = b.start.max(earliest);
                let room = (b.end - from).num_minutes();
                if room >= 5 {
                    let hi = (room - 1).min(20) as f64;
                    return from + minutes_f(rng.range_f64(2.0, hi));
                }
            }
            let next = self.block_at(b.end);
            if next.start < b.end {
                break;
            }
            b = next;
        }
        t + Duration::hours(3)
    }

    /// Where a window that is open at `t` until `until` has to end now that
    /// her day changed (an activity was planned or moved): at the first
    /// activity part from `t` on, or later block, where she is asleep or
    /// less reachable than 0.4. `None` when it can stay as it is.
    pub fn recut_window(
        &self,
        t: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Option<(DateTime<Utc>, String)> {
        let mut cur = self.block_at(t);
        // An activity that just started and leaves no room ends it now.
        if cur.planned.is_some()
            && cur.start >= t - Duration::minutes(2)
            && (cur.activity == Activity::Sleep || cur.availability < FREE_ENOUGH)
        {
            return Some((t, crate::presence::transition_reason(&cur)));
        }
        for _ in 0..48 {
            if cur.end >= until {
                return None;
            }
            let next = self.block_at(cur.end);
            if next.start < cur.end {
                return None;
            }
            if next.activity == Activity::Sleep || next.availability < FREE_ENOUGH {
                return Some((cur.end, transition_reason(&next)));
            }
            cur = next;
        }
        None
    }

    /// A window from `t` that would end at `want`, cut at the first later
    /// block where she is asleep or less reachable than [`FREE_ENOUGH`].
    fn window_until(&self, t: DateTime<Utc>, want: DateTime<Utc>) -> PickUp {
        let mut cur = self.block_at(t);
        let (until, reason) = loop {
            if want <= cur.end {
                break (want, session_end_reason(&self.block_at(want)));
            }
            let next = self.block_at(cur.end);
            if next.start < cur.end {
                break (cur.end, transition_reason(&next));
            }
            if next.activity == Activity::Sleep || next.availability < FREE_ENOUGH {
                break (cur.end, transition_reason(&next));
            }
            cur = next;
        };
        if until - t < Duration::minutes(MIN_WINDOW_MIN) {
            return PickUp::OneMessage;
        }
        PickUp::Window { until, reason }
    }
}

fn effective(block: &Block, rel: &Relationship, mood: &EmotionState) -> f64 {
    let level = |e: Emotion| unit(mood.get(e) as f64, 0.0);
    let mood_f = (1.0
        + 0.3 * level(Emotion::Loneliness)
        + 0.2 * level(Emotion::Boredom)
        + 0.2 * level(Emotion::Excitement)
        - 0.3 * level(Emotion::Stress)
        - 0.2 * level(Emotion::Sadness))
    .clamp(0.5, 1.4);
    let energy_f = if unit(mood.energy as f64, 0.7) < 0.3 {
        0.8
    } else {
        1.0
    };
    let affection = unit(rel.affection as f64, 0.3);
    let irritation = unit(rel.irritation as f64, 0.0);
    let bias = if rel.priority_bias.is_finite() {
        (rel.priority_bias as f64).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let pref_f = (0.7 + 0.5 * affection + 0.2 * bias - 0.4 * irritation).clamp(0.4, 1.3);
    (unit(block.availability as f64, 0.0) * mood_f * energy_f * pref_f).clamp(0.0, 1.0)
}
