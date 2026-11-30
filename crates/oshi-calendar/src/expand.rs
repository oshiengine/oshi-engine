//! Turning events into the occurrences that fall in a window: recurring
//! series are expanded, changed instances replace theirs, cancelled ones go.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use rrule::{RRule, Unvalidated};
use serde::{Deserialize, Serialize};

use crate::ics::{RawEvent, When};

/// Occurrences of one series inside a window, at most.
const MAX_PER_SERIES: u16 = 500;

/// One event at one time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Occurrence {
    pub uid: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub all_day: bool,
    pub summary: String,
    pub location: String,
    pub description: String,
    /// Part of a repeating series.
    pub recurring: bool,
}

impl Occurrence {
    fn overlaps(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> bool {
        if self.end > self.start {
            self.end > from && self.start < to
        } else {
            self.start >= from && self.start < to
        }
    }
}

/// How long an event lasts: DTEND, then DURATION, else a day for all-day
/// events and nothing for timed ones.
fn length(e: &RawEvent, start: When, floating: Tz) -> Duration {
    let d = match (e.end, e.duration) {
        (Some(end), _) => end.to_utc(floating) - start.to_utc(floating),
        (None, Some(d)) => d,
        (None, None) if start.is_date() => Duration::days(1),
        (None, None) => Duration::zero(),
    };
    d.max(Duration::zero())
}

/// Occurrences overlapping `[from, to)`, sorted by start. Floating times
/// and all-day dates are read in `floating`, the zone of the person.
pub fn expand(
    events: &[RawEvent],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    floating: Tz,
) -> Vec<Occurrence> {
    let mut changed: HashMap<&str, Vec<&RawEvent>> = HashMap::new();
    for e in events.iter().filter(|e| e.recurrence_id.is_some()) {
        changed.entry(e.uid.as_str()).or_default().push(e);
    }
    let mut out = Vec::new();
    let occ =
        |e: &RawEvent, start: DateTime<Utc>, len: Duration, all_day: bool, recurring: bool| {
            Occurrence {
                uid: e.uid.clone(),
                start,
                end: start + len,
                all_day,
                summary: e.summary.clone(),
                location: e.location.clone(),
                description: e.description.clone(),
                recurring,
            }
        };
    for e in events.iter().filter(|e| e.recurrence_id.is_none()) {
        let Some(start) = e.start else { continue };
        if e.cancelled {
            continue;
        }
        let len = length(e, start, floating);
        let all_day = start.is_date();
        let replaced: HashSet<i64> = changed
            .get(e.uid.as_str())
            .into_iter()
            .flatten()
            .filter_map(|c| c.recurrence_id)
            .map(|r| r.to_utc(floating).timestamp())
            .collect();
        let starts = match &e.rrule {
            Some(rule) => series(e, start, rule, from - len, to, floating)
                .unwrap_or_else(|| vec![start.to_utc(floating)]),
            None => std::iter::once(start)
                .chain(e.rdates.iter().copied())
                .map(|w| w.to_utc(floating))
                .collect(),
        };
        let recurring = e.rrule.is_some() || !e.rdates.is_empty();
        for s in starts {
            if replaced.contains(&s.timestamp()) {
                continue;
            }
            let o = occ(e, s, len, all_day, recurring);
            if o.overlaps(from, to) {
                out.push(o);
            }
        }
    }
    // Changed instances, wherever they moved to.
    for list in changed.values() {
        for c in list {
            let Some(start) = c.start else { continue };
            if c.cancelled {
                continue;
            }
            let o = occ(
                c,
                start.to_utc(floating),
                length(c, start, floating),
                start.is_date(),
                true,
            );
            if o.overlaps(from, to) {
                out.push(o);
            }
        }
    }
    out.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.uid.cmp(&b.uid)));
    out.dedup_by(|a, b| a.uid == b.uid && a.start == b.start);
    out
}

/// The rule with UNTIL in UTC, which the recurrence library requires. Many
/// files write a date (all-day series, as the RFC asks) or a local time.
fn until_in_utc(rule: &str, start: When, floating: Tz) -> String {
    rule.split(';')
        .map(|part| {
            let Some(v) = part
                .split_once('=')
                .filter(|(k, _)| k.trim().eq_ignore_ascii_case("UNTIL"))
                .map(|(_, v)| v.trim())
            else {
                return part.to_string();
            };
            if v.ends_with('Z') || v.ends_with('z') {
                return part.to_string();
            }
            let zone = match start {
                When::Zoned(_, z) => z,
                _ => floating,
            };
            let utc = if v.len() == 8 {
                let Ok(d) = chrono::NaiveDate::parse_from_str(v, "%Y%m%d") else {
                    return part.to_string();
                };
                match start {
                    // All-day series run on UTC midnights.
                    When::Date(_) => Some(Utc.from_utc_datetime(&d.and_time(NaiveTime::MIN))),
                    _ => d
                        .and_hms_opt(23, 59, 59)
                        .map(|n| crate::ics::local(zone, n)),
                }
            } else {
                chrono::NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S")
                    .ok()
                    .map(|n| match start {
                        When::Utc(_) => Utc.from_utc_datetime(&n),
                        _ => crate::ics::local(zone, n),
                    })
            };
            match utc {
                Some(t) => format!("UNTIL={}", t.format("%Y%m%dT%H%M%SZ")),
                None => part.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Starts of a recurring series between `from` and `to`. None when the rule
/// cannot be read; the caller then keeps the first occurrence.
fn series(
    e: &RawEvent,
    start: When,
    rule: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    floating: Tz,
) -> Option<Vec<DateTime<Utc>>> {
    // All-day series run on UTC midnights and map back to local dates.
    let tz: rrule::Tz = match start {
        When::Date(_) | When::Utc(_) => rrule::Tz::UTC,
        When::Floating(_) => floating.into(),
        When::Zoned(_, z) => z.into(),
    };
    let naive = match start {
        When::Date(d) => d.and_time(NaiveTime::MIN),
        When::Floating(n) | When::Zoned(n, _) => n,
        When::Utc(t) => t.naive_utc(),
    };
    let dt_start = tz.from_local_datetime(&naive).earliest()?;
    let rule = until_in_utc(rule, start, floating);
    let rule = rule.as_str();
    let rule: RRule<Unvalidated> = rule
        .parse()
        .or_else(|_| format!("RRULE:{rule}").parse())
        .map_err(|err| tracing::debug!(uid = %e.uid, %err, "unreadable RRULE"))
        .ok()?;
    let mut set = rule
        .build(dt_start)
        .map_err(|err| tracing::debug!(uid = %e.uid, %err, "invalid RRULE"))
        .ok()?;
    let in_tz = |w: &When| -> Option<DateTime<rrule::Tz>> {
        match (start, w) {
            (When::Date(_), When::Date(d)) => tz
                .from_local_datetime(&d.and_time(NaiveTime::MIN))
                .earliest(),
            (When::Date(_), _) => None,
            _ => Some(w.to_utc(floating).with_timezone(&tz)),
        }
    };
    for x in &e.exdates {
        if let Some(t) = in_tz(x) {
            set = set.exdate(t);
        }
    }
    for r in &e.rdates {
        if let Some(t) = in_tz(r) {
            set = set.rdate(t);
        }
    }
    // All-day dates sit a zone offset away from UTC midnight: widen by a day.
    let pad = if start.is_date() {
        Duration::days(1)
    } else {
        Duration::zero()
    };
    let dates = set
        .after((from - pad).with_timezone(&tz))
        .before((to + pad).with_timezone(&tz))
        .all(MAX_PER_SERIES)
        .dates;
    Some(
        dates
            .into_iter()
            .map(|d| match start {
                When::Date(_) => {
                    crate::ics::local(floating, d.naive_local().date().and_time(NaiveTime::MIN))
                }
                _ => d.with_timezone(&Utc),
            })
            .collect(),
    )
}
