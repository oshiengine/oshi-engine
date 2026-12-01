//! A worked-out trip: the ways to make it, which one she would pick, and
//! the short text her tool returns.

use chrono::{DateTime, Utc};
use oshi_core::character::TravelMeans;
use serde::{Deserialize, Serialize};

use crate::geo;
use crate::mode::Mode;
use crate::place::{Place, PlaceKind};

/// Public transport details from the router.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransitInfo {
    /// When to leave the door.
    pub leave_at: DateTime<Utc>,
    pub arrive_at: DateTime<Utc>,
    /// First line, e.g. "metro MEB" or "high-speed train FR 9624".
    pub line: String,
    /// Where she gets on.
    pub from_stop: String,
    /// When the first line leaves that stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_at: Option<DateTime<Utc>>,
    /// The longest ride, when it is not the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_line: Option<String>,
    pub changes: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteOption {
    pub mode: Mode,
    /// Door to door from the time asked, waiting for a connection included.
    pub minutes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance_m: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transit: Option<TransitInfo>,
    /// A guess from the straight-line distance, not a routed time.
    #[serde(default)]
    pub estimate: bool,
}

/// Where the times come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Looked up on the router (OpenStreetMap and timetables).
    Router,
    /// Made-up places: worked out from the board.
    Board,
    /// Real places without a lookup: a rough guess from the distance.
    Estimate,
}

/// One end of a trip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Endpoint {
    /// Place id; `None` for an address that was not saved.
    pub id: Option<String>,
    pub name: String,
    pub label: String,
    pub kind: PlaceKind,
}

impl Endpoint {
    pub fn of(p: &Place) -> Self {
        Self {
            id: Some(p.id.clone()).filter(|i| !i.is_empty()),
            name: p.name.clone(),
            label: p.label(),
            kind: p.kind,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Journey {
    pub from: Endpoint,
    pub to: Endpoint,
    pub depart_at: DateTime<Utc>,
    pub source: Source,
    /// Straight-line distance.
    pub straight_m: u32,
    /// Fastest first.
    pub options: Vec<RouteOption>,
    /// What she would usually take.
    pub pick: Option<Mode>,
    /// Why the times are guesses, when they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Journey {
    pub fn option(&self, mode: Mode) -> Option<&RouteOption> {
        self.options.iter().find(|o| o.mode == mode)
    }

    /// The option she would take: the picked one, else the fastest.
    pub fn chosen(&self) -> Option<&RouteOption> {
        self.pick
            .and_then(|m| self.option(m))
            .or_else(|| self.options.first())
    }
}

/// Times for every mode from the straight-line distance.
pub fn estimates(straight_m: f64) -> Vec<RouteOption> {
    Mode::ALL
        .into_iter()
        .filter_map(|m| {
            Some(RouteOption {
                mode: m,
                minutes: geo::estimate_minutes(m, straight_m)?,
                distance_m: Some(geo::path_m(straight_m)),
                transit: None,
                estimate: true,
            })
        })
        .collect()
}

/// Keeps the modes in `allowed`, fastest first.
pub fn keep(mut options: Vec<RouteOption>, allowed: &[Mode]) -> Vec<RouteOption> {
    options.retain(|o| allowed.contains(&o.mode));
    options.sort_by_key(|o| (o.minutes, o.mode));
    options
}

/// What she would usually take: walking when it is a short walk, else the
/// lowest of minutes times effort, with a taxi counted 30 minutes dearer
/// and public transport 3 minutes dearer without a pass.
pub fn pick(options: &[RouteOption], means: &TravelMeans) -> Option<Mode> {
    if let Some(w) = options.iter().find(|o| o.mode == Mode::Walk)
        && w.minutes <= 15
    {
        return Some(Mode::Walk);
    }
    let score = |o: &RouteOption| {
        let m = o.minutes as f64;
        match o.mode {
            Mode::Walk => m * 1.4,
            Mode::Bike => m * 1.15,
            Mode::Transit if means.transit_pass => m,
            Mode::Transit => m + 3.0,
            Mode::Taxi => m + 30.0,
            Mode::Car | Mode::Motorbike => m,
        }
    };
    options
        .iter()
        .min_by(|a, b| score(a).total_cmp(&score(b)).then(a.mode.cmp(&b.mode)))
        .map(|o| o.mode)
}

/// "45 min", "1 h 20 min", "2 days 3 h".
pub fn human_minutes(m: u32) -> String {
    match m {
        0..60 => format!("{m} min"),
        60..1440 if m.is_multiple_of(60) => format!("{} h", m / 60),
        60..1440 => format!("{} h {} min", m / 60, m % 60),
        _ => {
            let (d, h) = (m / 1440, (m % 1440) / 60);
            let days = if d == 1 {
                "1 day".into()
            } else {
                format!("{d} days")
            };
            if h == 0 {
                days
            } else {
                format!("{days} {h} h")
            }
        }
    }
}

fn distance(m: u32) -> String {
    if m < 1000 {
        format!("{} m", (m + 25) / 50 * 50)
    } else if m < 20_000 {
        format!("{:.1} km", m as f64 / 1000.0)
    } else {
        format!("{} km", (m + 500) / 1000)
    }
}

/// The tool's answer: one line per way, the usual one, and what to do.
/// Short on purpose, small models read it.
pub fn text(j: &Journey, tz: chrono_tz::Tz) -> String {
    let clock = |t: DateTime<Utc>| t.with_timezone(&tz).format("%H:%M").to_string();
    let mut out = format!(
        "From {} to {} (about {} in a straight line), leaving at {}:",
        j.from.label,
        j.to.label,
        distance(j.straight_m),
        clock(j.depart_at)
    );
    for o in &j.options {
        out.push_str(&format!(
            "\n- {}: {}",
            o.mode.phrase(),
            human_minutes(o.minutes)
        ));
        if let Some(t) = &o.transit {
            let changes = match t.changes {
                0 => "no change".to_string(),
                1 => "1 change".to_string(),
                n => format!("{n} changes"),
            };
            let stop = if t.from_stop.trim().is_empty() {
                String::new()
            } else {
                format!(" from {}", t.from_stop.trim())
            };
            let then = t
                .main_line
                .as_ref()
                .map(|m| format!(", then {m}"))
                .unwrap_or_default();
            out.push_str(&format!(
                " ({}{stop} at {}{then}; {changes})",
                t.line,
                clock(t.board_at.unwrap_or(t.leave_at))
            ));
        }
    }
    if j.options.is_empty() {
        out.push_str("\nThere is no way to get there that you can take.");
    }
    if j.source == Source::Estimate {
        out.push_str("\nThese are rough guesses from the distance.");
    }
    if let Some(m) = j.pick {
        out.push_str(&format!("\nYou would usually go {}.", m.phrase()));
    }
    if !j.options.is_empty() {
        out.push_str(" Pick one way and say it in your own words.");
    }
    out
}
