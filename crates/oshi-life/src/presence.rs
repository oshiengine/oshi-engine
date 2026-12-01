use chrono::{DateTime, Duration, NaiveDate, Timelike, Utc};
use oshi_core::emotion::{Emotion, EmotionState, Relationship};
use oshi_core::rng::SplitMix64;
use serde::{Deserialize, Serialize};

use crate::LifeSim;
use crate::activity::{Activity, Block};
use crate::tz::{next_day, prev_day};

/// Expected phone sessions per hour at full availability and sociability 0.5.
const SESSIONS_PER_HOUR: f64 = 3.0;
/// How far ahead presence looks for the next online window.
const LOOKAHEAD_DAYS: i64 = 2;

/// A stretch of time when she would be online on one platform, if her mood
/// lets her. `roll` is compared with the mood acceptance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnlineWindow {
    pub platform: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub roll: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresenceState {
    pub online: bool,
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
    pub activity: Activity,
    pub activity_label: String,
    /// Next different activity with its local start time, e.g. "dinner at 19:45".
    pub next_activity: Option<String>,
}

/// Share of online windows she actually uses in this mood:
/// `clamp(0.75 + 0.3*loneliness + 0.2*excitement + 0.1*boredom - 0.3*sadness
/// - 0.2*stress - 0.3*[energy < 0.3], 0.25, 1.0)`.
pub fn acceptance(mood: &EmotionState) -> f64 {
    let tired = if mood.energy < 0.3 { 1.0 } else { 0.0 };
    let a = 0.75
        + 0.3 * mood.get(Emotion::Loneliness) as f64
        + 0.2 * mood.get(Emotion::Excitement) as f64
        + 0.1 * mood.get(Emotion::Boredom) as f64
        - 0.3 * mood.get(Emotion::Sadness) as f64
        - 0.2 * mood.get(Emotion::Stress) as f64
        - 0.3 * tired;
    if a.is_finite() {
        a.clamp(0.25, 1.0)
    } else {
        0.75
    }
}

impl LifeSim {
    pub(crate) fn is_always_online(&self, platform: &str) -> bool {
        self.cfg
            .always_online
            .iter()
            .any(|p| p.eq_ignore_ascii_case(platform.trim()))
    }

    /// Candidate online windows for one local day. Deterministic per
    /// (seed, date, platform).
    ///
    /// Inside each block, session starts follow a Poisson process with rate
    /// `availability * (0.5 + sociability) * 3 * platform_factor` per hour,
    /// where the platform factor is 1.0 for her favourite platform, 0.7 for
    /// the second and 0.5 otherwise. Session length is log-normal with median
    /// `3 + 20 * availability²` minutes, cut at the end of the block.
    pub fn online_windows(&self, date: NaiveDate, platform: &str) -> Vec<OnlineWindow> {
        let plan = self.day_plan(date);
        let d = date.to_string();
        let key = platform.trim().to_lowercase();
        let mut rng = SplitMix64::from_parts(&[
            &self.profile.seed.to_le_bytes(),
            b"online",
            d.as_bytes(),
            key.as_bytes(),
        ]);
        let platform_f = match self.profile.platform_rank(platform.trim()) {
            0 => 1.0,
            1 => 0.7,
            _ => 0.5,
        };
        let soc = unit(self.profile.sociability as f64, 0.5);
        let mut out = Vec::new();
        for b in &plan.blocks {
            let a = unit(b.availability as f64, 0.0);
            let rate = a * (0.5 + soc) * SESSIONS_PER_HOUR * platform_f;
            if rate <= 0.0 {
                continue;
            }
            let median = 3.0 + 20.0 * a * a;
            let mut t = b.start;
            loop {
                let gap_h = -(1.0 - rng.next_f64()).ln() / rate;
                t += minutes_f(gap_h * 60.0);
                if t >= b.end {
                    break;
                }
                let len = rng.lognormal(median, 0.5).clamp(1.0, 90.0);
                let end = (t + minutes_f(len)).min(b.end);
                let roll = rng.next_f64();
                if end > t {
                    out.push(OnlineWindow {
                        platform: platform.to_string(),
                        start: t,
                        end,
                        roll,
                    });
                }
                t = end;
            }
        }
        out
    }

    /// Windows she accepts in this mood, from the local day before `t` up
    /// to the lookahead horizon.
    fn accepted_windows(
        &self,
        t: DateTime<Utc>,
        platform: &str,
        mood: &EmotionState,
    ) -> Vec<OnlineWindow> {
        let acc = acceptance(mood);
        let today = t.with_timezone(&self.tz).date_naive();
        let mut date = prev_day(today);
        let mut out = Vec::new();
        for _ in 0..(LOOKAHEAD_DAYS + 2) {
            out.extend(
                self.online_windows(date, platform)
                    .into_iter()
                    .filter(|w| w.roll < acc),
            );
            date = next_day(date);
        }
        out
    }

    /// Whether she is online on `platform` at `t`.
    ///
    /// Online iff `t` falls in a window whose roll is below
    /// [`acceptance`]. Platforms in `always_online` are always online; for
    /// them `since` is the start of the local day and `until` is two days
    /// ahead. Offline, `until` is the start of the next accepted window
    /// (or `t` plus two days when there is none).
    pub fn presence(&self, t: DateTime<Utc>, platform: &str, mood: &EmotionState) -> PresenceState {
        let block = self.block_at(t);
        let next_activity = self.next_distinct(&block).map(|n| {
            let local = n.start.with_timezone(&self.tz);
            format!("{} at {:02}:{:02}", n.label, local.hour(), local.minute())
        });
        let horizon = t + Duration::days(LOOKAHEAD_DAYS);
        if self.is_always_online(platform) {
            let since = self
                .day_plan(t.with_timezone(&self.tz).date_naive())
                .start()
                .unwrap_or(t);
            return PresenceState {
                online: true,
                since: since.min(t),
                until: horizon,
                activity: block.activity,
                activity_label: block.label,
                next_activity,
            };
        }
        let windows = self.accepted_windows(t, platform, mood);
        let (online, since, until) = match windows.iter().find(|w| w.start <= t && t < w.end) {
            Some(w) => (true, w.start, w.end),
            None => {
                let since = windows
                    .iter()
                    .filter(|w| w.end <= t)
                    .map(|w| w.end)
                    .next_back()
                    .unwrap_or(block.start.min(t));
                let until = windows
                    .iter()
                    .find(|w| w.start > t && w.start <= horizon)
                    .map_or(horizon, |w| w.start);
                (false, since, until)
            }
        };
        PresenceState {
            online,
            since,
            until,
            activity: block.activity,
            activity_label: block.label,
            next_activity,
        }
    }

    /// When she goes offline and a short reason, if she is online now on a
    /// platform that follows presence.
    pub fn next_offline(
        &self,
        t: DateTime<Utc>,
        platform: &str,
        mood: &EmotionState,
    ) -> Option<(DateTime<Utc>, String)> {
        if self.is_always_online(platform) {
            return None;
        }
        let p = self.presence(t, platform, mood);
        if !p.online {
            return None;
        }
        let cur = self.block_at(t);
        let reason = if p.until >= cur.end {
            let next = self.block_at(p.until);
            let next = if same_kind(&next, &cur) {
                self.next_distinct(&next).unwrap_or(next)
            } else {
                next
            };
            transition_reason(&next)
        } else {
            session_end_reason(&cur)
        };
        Some((p.until, reason))
    }

    /// How long before she reads and answers a message, using her favourite
    /// platform's online windows. See [`reply_delay_on`](Self::reply_delay_on).
    pub fn reply_delay(
        &self,
        t: DateTime<Utc>,
        rel: &Relationship,
        mood: &EmotionState,
        online: bool,
        roll: f64,
    ) -> Duration {
        let platform = self
            .profile
            .preferred_platforms
            .first()
            .cloned()
            .unwrap_or_default();
        self.reply_delay_on(t, &platform, rel, mood, online, roll)
    }

    /// How long before she reads and answers a message on `platform`.
    /// `roll` is uniform in `[0, 1)` from the caller.
    ///
    /// - Online: 3 to 60 seconds; faster with affection, excitement, joy and
    ///   energy, slower with irritation.
    /// - Awake but offline: she checks the phone as a Poisson process with
    ///   rate `availability * (0.5 + sociability) * 3` per hour, scaled by mood
    ///   and by how much she likes the sender. The result never goes past the
    ///   next online window start plus up to ten minutes. If the check would
    ///   land while she sleeps, it moves to after she wakes up.
    /// - Asleep: until she wakes, plus part of her morning routine. With very
    ///   high affection (> 0.85) a small chance (up to 5%) that a
    ///   notification wakes her and she answers within minutes.
    pub fn reply_delay_on(
        &self,
        t: DateTime<Utc>,
        platform: &str,
        rel: &Relationship,
        mood: &EmotionState,
        online: bool,
        roll: f64,
    ) -> Duration {
        let roll = if roll.is_finite() {
            roll.clamp(0.0, 0.999_999)
        } else {
            0.5
        };
        let affection = unit(rel.affection as f64, 0.3);
        let irritation = unit(rel.irritation as f64, 0.0);
        let bias = if rel.priority_bias.is_finite() {
            (rel.priority_bias as f64).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let energy = unit(mood.energy as f64, 0.7);
        let level = |e: Emotion| mood.get(e) as f64;

        if online {
            let speed = (0.4
                + 0.4 * affection
                + 0.2 * level(Emotion::Excitement)
                + 0.1 * level(Emotion::Joy)
                + 0.15 * bias
                - 0.3 * irritation
                + 0.3 * (energy - 0.5))
                .clamp(0.0, 1.0);
            let x = ((1.0 - speed) * 0.6 + roll * 0.4).clamp(0.0, 1.0);
            return seconds_f(3.0 + 57.0 * x);
        }

        let block = self.block_at(t);
        if block.activity == Activity::Sleep {
            let p_wake = if affection > 0.85 {
                0.01 + 0.04 * ((affection - 0.85) / 0.15).min(1.0)
            } else {
                0.0
            };
            if roll < p_wake {
                return minutes_f(2.0 + 8.0 * roll / p_wake);
            }
            let u = (roll - p_wake) / (1.0 - p_wake);
            return self.after_wake(&block, u) - t;
        }

        let soc = unit(self.profile.sociability as f64, 0.5);
        let mood_f = (1.0
            + 0.5 * level(Emotion::Loneliness)
            + 0.3 * level(Emotion::Boredom)
            + 0.2 * level(Emotion::Excitement)
            - 0.3 * level(Emotion::Stress)
            - 0.2 * level(Emotion::Sadness))
        .max(0.3);
        let pref_f = (0.5 + affection + 0.3 * bias - 0.5 * irritation).max(0.2);
        let energy_f = if energy < 0.3 { 0.7 } else { 1.0 };
        let rate = (unit(block.availability as f64, 0.0)
            * (0.5 + soc)
            * SESSIONS_PER_HOUR
            * mood_f
            * pref_f
            * energy_f)
            .max(0.05);
        let mins = (-(1.0 - roll).ln() / rate * 60.0).max(1.0);
        let mut at = t + minutes_f(mins);
        let landing = self.block_at(at);
        if landing.activity == Activity::Sleep {
            at = self.after_wake(&landing, roll * 0.5);
        }
        let p = self.presence(t, platform, mood);
        let cap = if p.online {
            t + minutes_f(1.0 + 9.0 * roll)
        } else {
            p.until + minutes_f(1.0 + 9.0 * roll)
        };
        (at.min(cap) - t).max(Duration::seconds(30))
    }

    /// When she would look at her phone after the sleep containing `block`:
    /// wake-up time plus a share `u` of the morning routine.
    fn after_wake(&self, block: &Block, u: f64) -> DateTime<Utc> {
        let mut end = block.end;
        for _ in 0..4 {
            let n = self.block_at(end);
            if n.activity != Activity::Sleep {
                break;
            }
            end = n.end;
        }
        let next = self.block_at(end);
        let routine = if next.activity == Activity::MorningRoutine {
            (next.end - next.start).num_seconds() as f64 / 60.0
        } else {
            10.0
        };
        end + minutes_f(routine * (0.2 + 0.8 * u.clamp(0.0, 1.0)))
    }

    /// A short reason for leaving when `next` starts, e.g. "work starts".
    pub fn leave_reason(&self, next: &Block) -> String {
        transition_reason(next)
    }

    /// The next block with a different activity or label.
    pub fn next_distinct(&self, b: &Block) -> Option<Block> {
        let mut cur = b.clone();
        for _ in 0..8 {
            let n = self.block_at(cur.end);
            if n.start < cur.end {
                return None;
            }
            if !same_kind(&n, b) {
                return Some(n);
            }
            cur = n;
        }
        None
    }

    /// The block before `b`, if it differs.
    pub(crate) fn prev_distinct(&self, b: &Block) -> Option<Block> {
        let p = self.block_at(b.start - Duration::seconds(1));
        (!same_kind(&p, b) && p.end <= b.start).then_some(p)
    }

    /// Target physical energy at `t`, for `EmotionEngine::decay` in
    /// oshi-emotion.
    ///
    /// A circadian curve `0.6 + 0.25*cos(2π(h - peak)/24)` with a small
    /// after-lunch dip, where the peak is at 10:00, 11:30 or 14:00 local for
    /// early, intermediate and night chronotypes. The current activity then
    /// shifts it: sleep targets 0.95, work, study, exercise and winding down
    /// lower it, meals, hobbies and free time raise it slightly.
    pub fn energy_target(&self, t: DateTime<Utc>) -> f32 {
        let block = self.block_at(t);
        if block.activity == Activity::Sleep {
            return 0.95;
        }
        let local = t.with_timezone(&self.tz);
        let h = local.hour() as f64 + local.minute() as f64 / 60.0;
        let peak = match self.profile.chronotype {
            oshi_core::character::Chronotype::Early => 10.0,
            oshi_core::character::Chronotype::Intermediate => 11.5,
            oshi_core::character::Chronotype::Night => 14.0,
        };
        let phase = 2.0 * std::f64::consts::PI * (h - peak) / 24.0;
        let dip_center = peak + 3.5;
        let dip = 0.07 * (-(h - dip_center).powi(2) / 2.0).exp();
        let circadian = 0.6 + 0.25 * phase.cos() - dip;
        let shift = match block.activity {
            Activity::Sleep => 0.0,
            Activity::MorningRoutine => -0.05,
            Activity::Commute => -0.05,
            Activity::Work => -0.08,
            Activity::Study => -0.08,
            Activity::Meal => 0.03,
            Activity::Chores => -0.05,
            Activity::Exercise => -0.15,
            Activity::Hobby => 0.03,
            Activity::Social => 0.02,
            Activity::Free => 0.03,
            Activity::WindDown => -0.1,
            Activity::Errand => -0.03,
            Activity::Outing => 0.0,
        };
        (circadian + shift).clamp(0.1, 1.0) as f32
    }
}

fn same_kind(a: &Block, b: &Block) -> bool {
    a.activity == b.activity
        && a.label == b.label
        && a.planned.as_ref().map(|p| p.id) == b.planned.as_ref().map(|p| p.id)
}

/// Why an online session ends when the next block starts.
pub(crate) fn transition_reason(next: &Block) -> String {
    if let Some(p) = &next.planned {
        return if p.travel && p.step == Some(0) {
            format!("time to leave for {}", p.title)
        } else {
            format!("time for {}", p.title)
        };
    }
    let l = next.label.as_str();
    match next.activity {
        Activity::Sleep if l.contains("nap") => "taking a nap".into(),
        Activity::Sleep => "going to sleep".into(),
        Activity::MorningRoutine => "getting ready".into(),
        Activity::Commute if l.contains("home") => "heading home".into(),
        Activity::Commute => "heading out".into(),
        Activity::Work if l.contains("shift") => "shift starts".into(),
        Activity::Work => "work starts".into(),
        Activity::Study if l == "in class" => "class starts".into(),
        Activity::Study => "time to study".into(),
        Activity::Meal if l.contains("break") => l.into(),
        Activity::Meal => format!("time for {l}"),
        Activity::Chores => l.into(),
        Activity::Exercise => match l {
            "at the gym" => "going to the gym".into(),
            "out for a run" => "going for a run".into(),
            "at a yoga class" => "yoga class".into(),
            _ => "time to work out".into(),
        },
        Activity::Hobby => format!("time for {l}"),
        Activity::Social if l.starts_with("out ") => "going out with friends".into(),
        Activity::Social => l.into(),
        Activity::Free => "taking a break from the phone".into(),
        Activity::WindDown => "getting ready for bed".into(),
        Activity::Errand => format!("time for {l}"),
        Activity::Outing => "going out".into(),
    }
}

/// Why a session ends in the middle of a block.
pub(crate) fn session_end_reason(cur: &Block) -> String {
    if let Some(p) = &cur.planned {
        return format!("busy with {}", p.title);
    }
    match cur.activity {
        Activity::Work => "back to work",
        Activity::Study => "back to studying",
        Activity::Meal => "eating",
        Activity::Social => "busy with friends",
        Activity::Commute => "almost there",
        Activity::Exercise => "working out",
        Activity::MorningRoutine => "getting ready",
        Activity::Sleep => "going back to sleep",
        Activity::Errand => "running errands",
        Activity::Outing => "out",
        Activity::Free | Activity::WindDown | Activity::Hobby | Activity::Chores => {
            "putting the phone down for a bit"
        }
    }
    .to_string()
}

pub(crate) fn minutes_f(m: f64) -> Duration {
    seconds_f(m * 60.0)
}

pub(crate) fn seconds_f(s: f64) -> Duration {
    let ms = if s.is_finite() {
        (s * 1000.0).clamp(0.0, 1e13)
    } else {
        0.0
    };
    Duration::milliseconds(ms as i64)
}

pub(crate) fn unit(v: f64, default: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        default
    }
}
