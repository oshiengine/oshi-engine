//! Activities: things she does on top of her day plan, like sushi at 8, a
//! film tonight or a run now. An activity covers a stretch of time made of
//! parts (steps), with free time where no part runs. Trips there and back
//! are parts too. While it lasts it takes the place of the plan's blocks,
//! so presence, availability, her scene and "Right now" all follow it.
//!
//! Everything here is pure. The engine stores the activities and hands
//! them over with [`LifeSim::with_activities`](crate::LifeSim::with_activities),
//! so the day stays the same for a given seed, date and stored activities.

use chrono::{DateTime, Duration, Utc};
use oshi_core::ids::{ActivityId, ChatId, ContactId, UserId};
use serde::{Deserialize, Serialize};

use crate::activity::{Activity, Block, DayPlan, PlannedRef};

/// Availability at most while she is out or on the way: under the 0.4 an
/// availability window needs, so going out ends a chat on the phone.
pub const OUT_CAP: f32 = 0.35;
/// Availability at most while she is with someone.
pub const COMPANY_CAP: f32 = 0.3;
/// Label of free time between parts.
pub const FREE_LABEL: &str = "free time";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityStatus {
    Planned,
    Running,
    Done,
    Cancelled,
}

impl ActivityStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ActivityStatus::Planned => "planned",
            ActivityStatus::Running => "running",
            ActivityStatus::Done => "done",
            ActivityStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim() {
            "planned" => ActivityStatus::Planned,
            "running" => ActivityStatus::Running,
            "done" => ActivityStatus::Done,
            "cancelled" => ActivityStatus::Cancelled,
            _ => return None,
        })
    }
}

/// How an activity came about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decider {
    /// She set it up with her tool.
    Her,
    /// She agreed to it in a chat without the tool; the engine caught it.
    Caught,
    /// The owner or an admin, through the API or the CLI.
    Admin,
    /// One of her own events, planned by the engine on her behalf.
    Event,
}

impl Decider {
    pub fn as_str(self) -> &'static str {
        match self {
            Decider::Her => "her",
            Decider::Caught => "caught",
            Decider::Admin => "admin",
            Decider::Event => "event",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim() {
            "her" => Decider::Her,
            "caught" => Decider::Caught,
            "admin" => Decider::Admin,
            "event" => Decider::Event,
            _ => return None,
        })
    }
}

/// Who decided it, and in which chat with whom.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecidedBy {
    pub by: Decider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<UserId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
}

/// Someone she does it with: a contact, and their user when they are one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Companion {
    pub contact_id: ContactId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<UserId>,
    pub name: String,
}

impl Companion {
    /// A user, whose contact has the same id.
    pub fn user(user_id: UserId, name: impl Into<String>) -> Self {
        Self {
            contact_id: user_id.into(),
            user_id: Some(user_id),
            name: name.into(),
        }
    }
}

/// Where it happens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivityPlace {
    /// A place she knows (`travel.md`), when it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    /// Novel mode scene she is in while she is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    /// Her home: she is not out.
    #[serde(default)]
    pub home: bool,
}

/// One part of an activity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub title: String,
    pub kind: Activity,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// A trip there or back, with the way she goes (`walk`, `transit`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub travel: Option<String>,
}

impl Step {
    pub fn minutes(&self) -> i64 {
        (self.end - self.start).num_minutes()
    }
}

/// A stretch of an activity: one of its steps, or free time between them.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// Index in `steps`; `None` for free time.
    pub step: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedActivity {
    pub id: ActivityId,
    pub title: String,
    pub kind: Activity,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub status: ActivityStatus,
    /// Sorted and not overlapping, inside `start..end`.
    pub steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<ActivityPlace>,
    #[serde(default)]
    pub with: Vec<Companion>,
    pub decided_by: DecidedBy,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// When she first meant to be there, once it was moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_from: Option<DateTime<Utc>>,
    /// Stopped before its planned end.
    #[serde(default)]
    pub ended_early: bool,
}

impl PlannedActivity {
    /// Whether it takes part in her day: anything but cancelled.
    pub fn counts(&self) -> bool {
        self.status != ActivityStatus::Cancelled
    }

    pub fn contains(&self, t: DateTime<Utc>) -> bool {
        self.start <= t && t < self.end
    }

    pub fn overlaps(&self, start: DateTime<Utc>, end: DateTime<Utc>) -> bool {
        self.start < end && start < self.end
    }

    /// One of her own events.
    pub fn is_event(&self) -> bool {
        self.decided_by.by == Decider::Event
    }

    /// Out of her home (or on the way).
    pub fn out(&self) -> bool {
        self.place.as_ref().is_some_and(|p| !p.home)
    }

    /// The status `now` gives it; cancelled stays cancelled.
    pub fn status_at(&self, now: DateTime<Utc>) -> ActivityStatus {
        match self.status {
            ActivityStatus::Cancelled => ActivityStatus::Cancelled,
            _ if now < self.start => ActivityStatus::Planned,
            _ if now < self.end => ActivityStatus::Running,
            _ => ActivityStatus::Done,
        }
    }

    /// When she is there: from the end of the trip there to the start of
    /// the trip back.
    pub fn stay(&self) -> (DateTime<Utc>, DateTime<Utc>) {
        let from = match self.steps.first() {
            Some(s) if s.travel.is_some() => s.end,
            _ => self.start,
        };
        let to = match self.steps.last() {
            Some(s) if s.travel.is_some() && self.steps.len() > 1 => s.start,
            _ => self.end,
        };
        (from, to.max(from))
    }

    /// The trip there, when there is one.
    pub fn leg_there(&self) -> Option<&Step> {
        self.steps.first().filter(|s| s.travel.is_some())
    }

    /// The trip back, when there is one.
    pub fn leg_back(&self) -> Option<&Step> {
        (self.steps.len() > 1)
            .then(|| self.steps.last())
            .flatten()
            .filter(|s| s.travel.is_some())
    }

    /// Steps and the free time between them, covering `start..end`.
    pub fn parts(&self) -> Vec<Part> {
        let mut out = Vec::new();
        let mut at = self.start;
        for (i, s) in self.steps.iter().enumerate() {
            let start = s.start.max(at).min(self.end);
            let end = s.end.min(self.end);
            if start > at {
                out.push(Part {
                    start: at,
                    end: start,
                    step: None,
                });
            }
            if end > start {
                out.push(Part {
                    start,
                    end,
                    step: Some(i),
                });
                at = end;
            }
        }
        if at < self.end {
            out.push(Part {
                start: at,
                end: self.end,
                step: None,
            });
        }
        out
    }

    /// The part running at `t`.
    pub fn part_at(&self, t: DateTime<Utc>) -> Option<Part> {
        self.parts().into_iter().find(|p| p.start <= t && t < p.end)
    }

    pub fn part_label(&self, p: &Part) -> String {
        match p.step.and_then(|i| self.steps.get(i)) {
            Some(s) => s.title.clone(),
            None => FREE_LABEL.into(),
        }
    }

    /// The title with who comes along, e.g. "sushi at Sushi Ko with Ana".
    pub fn summary(&self) -> String {
        // Names the title has already are not said twice.
        let title = format!(" {} ", oshi_core::text::fold_words(&self.title).join(" "));
        let names: Vec<&str> = self
            .with
            .iter()
            .map(|c| c.name.as_str())
            .filter(|n| {
                let w = oshi_core::text::fold_words(n).join(" ");
                w.is_empty() || !title.contains(&format!(" {w} "))
            })
            .collect();
        let with = match names.as_slice() {
            [] => String::new(),
            [one] => format!(" with {one}"),
            [rest @ .., last] => format!(" with {} and {last}", rest.join(", ")),
        };
        format!("{}{with}", self.title)
    }

    /// Moves the whole activity by `delta`.
    pub fn shift(&mut self, delta: Duration) {
        self.start += delta;
        self.end += delta;
        for s in &mut self.steps {
            s.start += delta;
            s.end += delta;
        }
    }

    /// Makes the stay `minutes` long. The trip back moves with its end;
    /// parts that no longer fit are cut. Nothing before `now` changes, and
    /// a stay that is over stays as it was.
    pub fn set_stay_minutes(&mut self, minutes: u32, now: DateTime<Utc>) -> bool {
        let (from, old_to) = self.stay();
        if old_to <= now {
            return false;
        }
        let mut to = from + Duration::minutes(minutes.max(1) as i64);
        if to < now {
            to = now;
        }
        let delta = to - old_to;
        let back = self.leg_back().is_some();
        let n = self.steps.len();
        let mut keep = Vec::with_capacity(n);
        for (i, mut s) in self.steps.drain(..).enumerate() {
            if back && i + 1 == n {
                s.start += delta;
                s.end += delta;
                keep.push(s);
                continue;
            }
            if s.travel.is_none() && s.end == old_to && s.start < to {
                // The part that filled the stay to its end follows it.
                s.end = to;
                keep.push(s);
            } else if s.travel.is_some() || s.end <= to {
                keep.push(s);
            } else if s.start < to {
                s.end = to;
                keep.push(s);
            }
        }
        self.steps = keep;
        self.end += delta;
        self.end = self.end.max(to);
        true
    }

    /// Changes the length of one step. The steps after it, and the end,
    /// move by the same amount. A step that is over does not change.
    pub fn set_step_minutes(&mut self, i: usize, minutes: u32, now: DateTime<Utc>) -> bool {
        let Some(s) = self.steps.get(i) else {
            return false;
        };
        if s.end <= now {
            return false;
        }
        let mut end = s.start + Duration::minutes(minutes.max(1) as i64);
        if end < now {
            end = now;
        }
        let delta = end - s.end;
        self.steps[i].end = end;
        for s in self.steps.iter_mut().skip(i + 1) {
            s.start += delta;
            s.end += delta;
        }
        self.end += delta;
        true
    }

    /// Drops one step; a running one stops now. The parts after it move up
    /// until the trip back, so the time left is free before it. The end
    /// moves back when it was the last one.
    pub fn remove_step(&mut self, i: usize, now: DateTime<Utc>) -> bool {
        let Some(s) = self.steps.get(i).cloned() else {
            return false;
        };
        if s.end <= now {
            return false;
        }
        let last = i + 1 == self.steps.len();
        let gone = if s.start < now {
            self.steps[i].end = now;
            s.end - now
        } else {
            self.steps.remove(i);
            // No trip there: it starts with the next part.
            if i == 0
                && s.travel.is_some()
                && let Some(first) = self.steps.first()
            {
                self.start = first.start;
            }
            s.end - s.start
        };
        if s.travel.is_none() {
            let from = if s.start < now { i + 1 } else { i };
            for st in self.steps.iter_mut().skip(from) {
                if st.travel.is_some() {
                    break;
                }
                st.start -= gone;
                st.end -= gone;
            }
        }
        if last {
            let prev = self.steps.iter().map(|s| s.end).max().unwrap_or(self.start);
            self.end = prev.max(now).max(self.start + Duration::minutes(1));
        }
        true
    }

    /// Ends it at `now`: the running step stops, later ones go.
    pub fn stop(&mut self, now: DateTime<Utc>) {
        if now >= self.end {
            return;
        }
        let end = now.max(self.start);
        self.steps.retain(|s| s.start < end);
        if let Some(s) = self.steps.last_mut()
            && s.end > end
        {
            s.end = end;
        }
        self.end = end;
        self.ended_early = true;
    }
}

/// A trip there or back, computed by the engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Leg {
    pub minutes: u32,
    /// The way she goes: `walk`, `bike`, `motorbike`, `car`, `transit`, `taxi`.
    pub mode: String,
    /// Where to, as she would say it: "Sushi Ko", "home".
    pub to: String,
}

impl Leg {
    /// "walking to Sushi Ko", "on public transport home".
    pub fn label(&self) -> String {
        let home = self.to == "home";
        let to = if home {
            "home".to_string()
        } else {
            format!("to {}", self.to)
        };
        match self.mode.as_str() {
            "walk" => format!("walking {to}"),
            "bike" => format!("cycling {to}"),
            "motorbike" => format!("riding the scooter {to}"),
            "car" => format!("driving {to}"),
            "taxi" => format!("in a taxi {to}"),
            "transit" => format!("on public transport {to}"),
            _ => format!("on the way {to}"),
        }
    }
}

/// What an activity is made from before it has times.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub title: String,
    pub kind: Activity,
    /// When the stay begins (she is there).
    pub stay_start: DateTime<Utc>,
    pub stay_minutes: u32,
    /// Parts in order, with their minutes. Empty: the whole stay is one part.
    pub parts: Vec<(String, u32)>,
    pub there: Option<Leg>,
    pub back: Option<Leg>,
}

impl Draft {
    /// Start, end and steps. The trip there ends when the stay starts; the
    /// parts follow each other from there, and what is left of the stay is
    /// free time before the trip back. The stay is at least as long as its
    /// parts.
    pub fn layout(&self) -> (DateTime<Utc>, DateTime<Utc>, Vec<Step>) {
        let mut steps = Vec::new();
        let min = |m: u32| Duration::minutes(m.max(1) as i64);
        let start = match &self.there {
            Some(l) => self.stay_start - min(l.minutes),
            None => self.stay_start,
        };
        if let Some(l) = &self.there {
            steps.push(Step {
                title: l.label(),
                kind: Activity::Commute,
                start,
                end: self.stay_start,
                travel: Some(l.mode.clone()),
            });
        }
        let parts: Vec<(String, u32)> = if self.parts.is_empty() {
            vec![(self.title.clone(), self.stay_minutes)]
        } else {
            self.parts.clone()
        };
        let mut at = self.stay_start;
        for (title, m) in parts {
            let end = at + min(m);
            steps.push(Step {
                title,
                kind: self.kind,
                start: at,
                end,
                travel: None,
            });
            at = end;
        }
        let stay_end = at.max(self.stay_start + min(self.stay_minutes));
        let mut end = stay_end;
        if let Some(l) = &self.back {
            end = stay_end + min(l.minutes);
            steps.push(Step {
                title: l.label(),
                kind: Activity::Commute,
                start: stay_end,
                end,
                travel: Some(l.mode.clone()),
            });
        }
        (start, end, steps)
    }
}

/// How reachable she is during one part: the kind's availability, at most
/// [`OUT_CAP`] while out or on the way and [`COMPANY_CAP`] with company.
/// Free time is 0.9 at home.
pub fn part_availability(a: &PlannedActivity, p: &Part, base: &dyn Fn(Activity) -> f32) -> f32 {
    let step = p.step.and_then(|i| a.steps.get(i));
    let travel = step.is_some_and(|s| s.travel.is_some());
    let mut v = match step {
        Some(s) => base(s.kind),
        None => Activity::Free.base_availability(),
    };
    if a.out() || travel {
        v = v.min(OUT_CAP);
    }
    if !a.with.is_empty() {
        v = v.min(COMPANY_CAP);
    }
    v.clamp(0.0, 1.0)
}

/// The blocks an activity puts in her day.
pub(crate) fn blocks_of(a: &PlannedActivity, base: &dyn Fn(Activity) -> f32) -> Vec<Block> {
    a.parts()
        .into_iter()
        .map(|p| {
            let step = p.step.and_then(|i| a.steps.get(i));
            let travel = step.is_some_and(|s| s.travel.is_some());
            let scene = (!travel)
                .then(|| a.place.as_ref().and_then(|pl| pl.scene.clone()))
                .flatten();
            Block {
                start: p.start,
                end: p.end,
                activity: step.map_or(Activity::Free, |s| s.kind),
                label: a.part_label(&p),
                availability: part_availability(a, &p, base),
                planned: Some(PlannedRef {
                    id: a.id,
                    title: a.title.clone(),
                    step: p.step,
                    travel,
                    away: travel || (a.out() && scene.is_none()),
                    scene,
                    event: a.is_event(),
                }),
                fixed: None,
            }
        })
        .collect()
}

/// Puts the activities over the plan's blocks for that day. Later
/// activities win where two overlap; the engine does not let that happen.
pub(crate) fn overlay(
    plan: &mut DayPlan,
    acts: &[PlannedActivity],
    base: &dyn Fn(Activity) -> f32,
) {
    let (Some(d0), Some(d1)) = (plan.start(), plan.end()) else {
        return;
    };
    let mut list: Vec<&PlannedActivity> = acts
        .iter()
        .filter(|a| a.counts() && a.overlaps(d0, d1))
        .collect();
    list.sort_by_key(|a| a.start);
    for a in list {
        let (a0, a1) = (a.start.max(d0), a.end.min(d1));
        let mut out = Vec::with_capacity(plan.blocks.len() + a.steps.len() + 2);
        for b in plan.blocks.drain(..) {
            if b.end <= a0 || b.start >= a1 {
                out.push(b);
                continue;
            }
            if b.start < a0 {
                out.push(Block {
                    end: a0,
                    ..b.clone()
                });
            }
            if b.end > a1 {
                out.push(Block { start: a1, ..b });
            }
        }
        for mut b in blocks_of(a, base) {
            b.start = b.start.max(d0);
            b.end = b.end.min(d1);
            if b.end > b.start {
                out.push(b);
            }
        }
        out.sort_by_key(|b| b.start);
        plan.blocks = out;
    }
}
