//! Keeping looked-up routes and counting requests, so the router is asked
//! as little as possible.
//!
//! A plan is kept per pair of points (rounded to about 10 m), local
//! weekday and half hour: connections at 09:00 on a Tuesday serve every
//! later Tuesday at 09:00 to 09:29, shifted to that day. Walking, cycling
//! and driving times do not depend on the time, so any kept plan for the
//! pair answers those.

use chrono::{DateTime, Datelike, Duration, NaiveDate, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::motis::{Direct, Planned, SLOT_SECS, TransitTrip};
use crate::route::TransitInfo;

/// Start of the half hour `at` falls in, in `tz`.
pub fn slot_start(at: DateTime<Utc>, tz: chrono_tz::Tz) -> DateTime<Utc> {
    let local = at.with_timezone(&tz);
    let minute = local.minute() / 30 * 30;
    let start = oshi_core::time::local_at(tz, local.date_naive(), local.hour(), minute)
        .filter(|s| *s <= at);
    start.unwrap_or_else(|| at - Duration::seconds(at.timestamp().rem_euclid(SLOT_SECS)))
}

fn point(p: (f64, f64)) -> String {
    format!("{:.4},{:.4}", p.0, p.1)
}

/// Key prefix shared by every kept plan between two points.
pub fn pair_key(from: (f64, f64), to: (f64, f64)) -> String {
    format!("{}>{}", point(from), point(to))
}

/// Key of the plan for the half hour `slot` (a [`slot_start`]).
pub fn plan_key(
    from: (f64, f64),
    to: (f64, f64),
    slot: DateTime<Utc>,
    tz: chrono_tz::Tz,
) -> String {
    let local = slot.with_timezone(&tz);
    format!(
        "{}:{}:{:02}{:02}",
        pair_key(from, to),
        local.weekday(),
        local.hour(),
        local.minute()
    )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptDirect {
    pub seconds: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance_m: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptTrip {
    /// Seconds after the start of the half hour it leaves.
    pub leave_after: i64,
    pub seconds: u32,
    pub line: String,
    #[serde(default)]
    pub from_stop: String,
    /// Seconds after leaving the door that the first line leaves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_after: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_line: Option<String>,
    #[serde(default)]
    pub changes: u32,
}

/// A plan as kept in the settings table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptPlan {
    pub fetched_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walk: Option<KeptDirect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bike: Option<KeptDirect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub car: Option<KeptDirect>,
    #[serde(default)]
    pub trips: Vec<KeptTrip>,
}

fn kept(d: Option<Direct>) -> Option<KeptDirect> {
    d.map(|d| KeptDirect {
        seconds: d.seconds,
        distance_m: d.distance_m,
    })
}

fn direct(d: &Option<KeptDirect>) -> Option<Direct> {
    d.as_ref().map(|d| Direct {
        seconds: d.seconds,
        distance_m: d.distance_m,
    })
}

impl KeptPlan {
    pub fn keep(p: &Planned, slot: DateTime<Utc>, now: DateTime<Utc>) -> Self {
        Self {
            fetched_at: now,
            walk: kept(p.walk),
            bike: kept(p.bike),
            car: kept(p.car),
            trips: p
                .transit
                .iter()
                .map(|t| KeptTrip {
                    leave_after: (t.info.leave_at - slot).num_seconds(),
                    seconds: t.seconds,
                    line: t.info.line.clone(),
                    from_stop: t.info.from_stop.clone(),
                    board_after: t.info.board_at.map(|b| (b - t.info.leave_at).num_seconds()),
                    main_line: t.info.main_line.clone(),
                    changes: t.info.changes,
                })
                .collect(),
        }
    }

    /// The plan for the half hour `slot`, possibly on another day.
    pub fn planned(&self, slot: DateTime<Utc>) -> Planned {
        Planned {
            walk: direct(&self.walk),
            bike: direct(&self.bike),
            car: direct(&self.car),
            // Checked math: a kept number out of range drops that trip.
            transit: self
                .trips
                .iter()
                .filter_map(|t| {
                    let after = |base: DateTime<Utc>, s: i64| {
                        base.checked_add_signed(Duration::try_seconds(s)?)
                    };
                    let leave_at = after(slot, t.leave_after)?;
                    Some(TransitTrip {
                        info: TransitInfo {
                            leave_at,
                            arrive_at: after(leave_at, t.seconds as i64)?,
                            line: t.line.clone(),
                            from_stop: t.from_stop.clone(),
                            board_at: t.board_after.and_then(|b| after(leave_at, b)),
                            main_line: t.main_line.clone(),
                            changes: t.changes,
                        },
                        seconds: t.seconds,
                    })
                })
                .collect(),
        }
    }

    pub fn fresh(&self, now: DateTime<Utc>, days: u32) -> bool {
        now - self.fetched_at < Duration::days(days as i64)
    }
}

/// Requests made on one day (UTC), kept across restarts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct DailyCount {
    pub day: Option<NaiveDate>,
    pub count: u32,
}

impl DailyCount {
    pub fn used(&self, today: NaiveDate) -> u32 {
        if self.day == Some(today) {
            self.count
        } else {
            0
        }
    }

    /// Counts one request when the day has room under `limit`.
    pub fn take(&mut self, today: NaiveDate, limit: u32) -> bool {
        if self.day != Some(today) {
            self.day = Some(today);
            self.count = 0;
        }
        if self.count >= limit {
            return false;
        }
        self.count += 1;
        true
    }
}
