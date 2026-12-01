use chrono::{DateTime, Duration, Timelike, Utc};

use crate::LifeSim;
use crate::activity::{Activity, Block};
use crate::planned::PlannedActivity;
use crate::season::season;
use crate::tz::city;

impl LifeSim {
    /// Prompt block with her local date, time, city, season and part of day,
    /// what she is doing and what comes next, in second person. For example:
    /// "It is Sunday, 29 November 2026, 20:14 in Rome (autumn evening). You
    /// are relaxing at home after dinner. Next: winding down around 23:00."
    pub fn describe_now(&self, t: DateTime<Utc>) -> String {
        self.describe_now_with(t, true)
    }

    /// Like [`describe_now`](Self::describe_now); without `phone` it leaves
    /// out how often she can look at her phone, for meetings in person.
    pub fn describe_now_with(&self, t: DateTime<Utc>, phone: bool) -> String {
        let local = t.with_timezone(&self.tz);
        let season = season(local.date_naive(), self.tz.name());
        let part = match local.hour() {
            5..=11 => "morning",
            12..=16 => "afternoon",
            17..=21 => "evening",
            _ => "night",
        };
        let mut out = format!(
            "It is {} in {} ({} {}).",
            local.format("%A, %-d %B %Y, %H:%M"),
            city(self.tz.name()),
            season.as_str(),
            part
        );
        let block = self.block_at(t);
        if let Some(a) = block.planned.as_ref().and_then(|r| self.activity(&r.id)) {
            out.push(' ');
            out.push_str(&self.activity_now(a, t));
            if phone && block.availability < 0.35 {
                out.push_str(" You can only glance at your phone now and then.");
            }
            let after = self.block_at(a.end);
            if after.planned.is_none() && after.start >= a.end {
                out.push_str(&format!(
                    " After that: {} around {}.",
                    next_phrase(&after),
                    self.quarter(after.start)
                ));
            }
            return out;
        }
        let after = self
            .prev_distinct(&block)
            .filter(|p| t - p.end <= Duration::hours(2))
            .and_then(|p| after_phrase(&block, &p));
        out.push(' ');
        out.push_str(&now_sentence(&block, after.as_deref()));
        if let Some(done) = self.just_done(t) {
            out.push(' ');
            out.push_str(&done);
        }
        if phone && block.activity != Activity::Sleep && block.availability < 0.35 {
            out.push_str(" You can only glance at your phone now and then.");
        }
        if let Some(next) = self.next_distinct(&block) {
            match next.planned.as_ref().and_then(|r| self.activity(&r.id)) {
                Some(a) => out.push_str(&format!(" Next: {}.", self.coming(a))),
                None => out.push_str(&format!(
                    " Next: {} around {}.",
                    next_phrase(&next),
                    self.quarter(next.start)
                )),
            }
        }
        out
    }

    /// Local `HH:MM` of `t`.
    pub fn hm(&self, t: DateTime<Utc>) -> String {
        t.with_timezone(&self.tz).format("%H:%M").to_string()
    }

    /// Local time of `t` rounded to a quarter hour, for plan blocks.
    fn quarter(&self, t: DateTime<Utc>) -> String {
        let at = t.with_timezone(&self.tz);
        let m = (at.hour() * 60 + at.minute() + 7) / 15 * 15 % 1440;
        format!("{:02}:{:02}", m / 60, m % 60)
    }

    /// "sushi at Sushi Ko with Ana at 20:00 (you leave at 19:40)".
    fn coming(&self, a: &PlannedActivity) -> String {
        let (stay, _) = a.stay();
        let leave = match a.leg_there() {
            Some(l) => format!(" (you leave at {})", self.hm(l.start)),
            None => String::new(),
        };
        format!("{} at {}{leave}", a.summary(), self.hm(stay))
    }

    /// What she is doing inside an activity: the activity, the part now
    /// with the time left, and the parts still to come.
    pub fn activity_now(&self, a: &PlannedActivity, t: DateTime<Utc>) -> String {
        let mut out = format!(
            "Your activity now: {} ({} to {}).",
            a.summary(),
            self.hm(a.start),
            self.hm(a.end)
        );
        let parts = a.parts();
        let Some(i) = parts.iter().position(|p| p.start <= t && t < p.end) else {
            return out;
        };
        let cur = &parts[i];
        let left = ((cur.end - t).num_seconds() as f64 / 60.0).ceil().max(1.0) as i64;
        out.push_str(&format!(
            " Right now: {}, {left} more {}.",
            a.part_label(cur),
            if left == 1 { "minute" } else { "minutes" }
        ));
        let next: Vec<String> = parts[i + 1..]
            .iter()
            .take(3)
            .map(|p| format!("{} at {}", a.part_label(p), self.hm(p.start)))
            .collect();
        if !next.is_empty() {
            out.push_str(&format!(
                " Then: {}; it ends at {}.",
                next.join(", "),
                self.hm(a.end)
            ));
        }
        out
    }

    /// A line about an activity or part that ended in the last minutes.
    fn just_done(&self, t: DateTime<Utc>) -> Option<String> {
        let a = self
            .activities()
            .iter()
            .filter(|a| a.counts() && a.end <= t && t - a.end <= Duration::minutes(45))
            .max_by_key(|a| a.end)?;
        let ago = (t - a.end).num_minutes();
        Some(if ago < 2 {
            format!("You just finished {}.", a.summary())
        } else {
            format!(
                "You finished {} at {}, {ago} minutes ago.",
                a.summary(),
                self.hm(a.end)
            )
        })
    }

    /// Upcoming activities for her prompt, soonest first, e.g. "Your plans:
    /// today at 20:00, sushi at Sushi Ko with Ana (you leave at 19:40, back
    /// around 21:40)." `None` when there are none in the next two days.
    pub fn plans_line(&self, t: DateTime<Utc>, max: usize) -> Option<String> {
        let list = self.upcoming(t, t + Duration::hours(48));
        if list.is_empty() {
            return None;
        }
        let today = t.with_timezone(&self.tz).date_naive();
        let items: Vec<String> = list
            .iter()
            .take(max)
            .map(|a| {
                let (stay, _) = a.stay();
                let d = stay.with_timezone(&self.tz).date_naive();
                let day = if d == today {
                    "today".to_string()
                } else if d == crate::tz::next_day(today) {
                    "tomorrow".to_string()
                } else {
                    stay.with_timezone(&self.tz).format("%A").to_string()
                };
                let mut extra = Vec::new();
                if let Some(l) = a.leg_there() {
                    extra.push(format!("you leave at {}", self.hm(l.start)));
                }
                extra.push(format!(
                    "{} around {}",
                    if a.leg_back().is_some() {
                        "back"
                    } else {
                        "done"
                    },
                    self.hm(a.end)
                ));
                format!(
                    "{day} at {}, {} ({})",
                    self.hm(stay),
                    a.summary(),
                    extra.join(", ")
                )
            })
            .collect();
        Some(format!("Your plans: {}.", items.join("; ")))
    }
}

fn now_sentence(b: &Block, after: Option<&str>) -> String {
    let l = b.label.as_str();
    let core = match b.activity {
        Activity::Sleep if l.contains("nap") => "You were taking a nap".to_string(),
        Activity::Sleep => "You are in bed and were asleep".to_string(),
        Activity::MorningRoutine if l == "slow morning" => {
            "You woke up not long ago and are having a slow morning".to_string()
        }
        Activity::MorningRoutine => format!("You woke up not long ago and are {l}"),
        Activity::Meal if l == "a break" => "You are on a break".to_string(),
        Activity::Meal if l.contains("break") => format!("You are on your {l}"),
        Activity::Meal => format!("You are having {l}"),
        Activity::Hobby => format!("You are spending some time on {l}"),
        _ => format!("You are {l}"),
    };
    match after {
        Some(a) => format!("{core} {a}."),
        None => format!("{core}."),
    }
}

/// "after dinner", "after work" and similar, when it adds context.
fn after_phrase(cur: &Block, prev: &Block) -> Option<String> {
    if !matches!(
        cur.activity,
        Activity::Free | Activity::Hobby | Activity::WindDown | Activity::Chores
    ) {
        return None;
    }
    if cur.start - prev.end > Duration::minutes(5) {
        return None;
    }
    let l = prev.label.as_str();
    let p = match prev.activity {
        Activity::Meal if l.contains("dinner") => "after dinner",
        Activity::Meal if l.contains("lunch") => "after lunch",
        Activity::Work => "after work",
        Activity::Study => "after studying",
        Activity::Exercise => "after working out",
        Activity::Social => "after seeing friends",
        Activity::Outing => "after going out",
        Activity::Commute if l.contains("home") => "after getting home",
        _ => return None,
    };
    Some(p.to_string())
}

fn next_phrase(b: &Block) -> String {
    let l = b.label.as_str();
    match b.activity {
        Activity::Sleep if l.contains("nap") => "a nap".into(),
        Activity::Sleep => "going to sleep".into(),
        Activity::MorningRoutine => "getting up".into(),
        Activity::Work if l.contains("shift") => l.into(),
        Activity::Work => "work".into(),
        Activity::Free => "some free time".into(),
        Activity::WindDown => "winding down".into(),
        _ => l.into(),
    }
}
