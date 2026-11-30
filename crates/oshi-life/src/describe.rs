use chrono::{DateTime, Duration, Timelike, Utc};

use crate::LifeSim;
use crate::activity::{Activity, Block};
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
        let after = self
            .prev_distinct(&block)
            .filter(|p| t - p.end <= Duration::hours(2))
            .and_then(|p| after_phrase(&block, &p));
        out.push(' ');
        out.push_str(&now_sentence(&block, after.as_deref()));
        if phone && block.activity != Activity::Sleep && block.availability < 0.35 {
            out.push_str(" You can only glance at your phone now and then.");
        }
        if let Some(next) = self.next_distinct(&block) {
            let at = next.start.with_timezone(&self.tz);
            let m = (at.hour() * 60 + at.minute() + 7) / 15 * 15 % 1440;
            out.push_str(&format!(
                " Next: {} around {:02}:{:02}.",
                next_phrase(&next),
                m / 60,
                m % 60
            ));
        }
        out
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
