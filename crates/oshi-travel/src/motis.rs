//! Requests to a MOTIS 2 server and what comes back. Transitous
//! (<https://transitous.org/api/>) runs one on OpenStreetMap data and open
//! timetables; owners can run their own.
//!
//! One `GET /api/v6/plan` gives walking, cycling and driving times (the
//! `direct` list) and public transport (`itineraries`) together.
//! `GET /api/v1/geocode` turns an address or a name into coordinates.
//! Names from the server are cleaned before they reach a prompt.

use chrono::{DateTime, Utc};
use oshi_core::text::{clean_name, fold_words, truncate_chars};
use serde_json::Value;
use url::Url;

use crate::route::TransitInfo;

/// Longest direct trip asked for: six hours.
const MAX_DIRECT_SECS: u32 = 6 * 3600;
/// Connections are asked for a half hour at a time, so one answer serves
/// every question in that half hour.
pub const SLOT_SECS: i64 = 1800;
const MAX_NAME: usize = 60;

/// A walking, cycling or driving trip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Direct {
    pub seconds: u32,
    pub distance_m: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TransitTrip {
    pub info: TransitInfo,
    /// From leaving the door to arriving.
    pub seconds: u32,
}

/// What `/plan` found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Planned {
    pub walk: Option<Direct>,
    pub bike: Option<Direct>,
    pub car: Option<Direct>,
    /// Public transport connections in the search window.
    pub transit: Vec<TransitTrip>,
}

impl Planned {
    /// The connection leaving at `at` or later that arrives first.
    pub fn transit_after(&self, at: DateTime<Utc>) -> Option<&TransitTrip> {
        let from = at - chrono::Duration::minutes(1);
        self.transit
            .iter()
            .filter(|t| t.info.leave_at >= from)
            .min_by_key(|t| (t.info.arrive_at, t.info.changes))
    }
}

/// A place the geocoder found.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GeoMatch {
    pub name: String,
    /// Street and town, as one line.
    pub address: String,
    pub lat: f64,
    pub lon: f64,
    /// `ADDRESS`, `PLACE` or `STOP`.
    pub kind: String,
}

fn endpoint(base: &str, path: &str) -> Result<Url, String> {
    let base = base.trim().trim_end_matches('/');
    Url::parse(&format!("{base}/{path}")).map_err(|_| format!("`{base}` is not an address"))
}

fn coords(p: (f64, f64)) -> String {
    format!("{:.6},{:.6}", p.0, p.1)
}

/// `/api/v6/plan` from `from` to `to` (latitude, longitude), for
/// connections leaving in the half hour from `slot`.
pub fn plan_url(
    base: &str,
    from: (f64, f64),
    to: (f64, f64),
    slot: DateTime<Utc>,
) -> Result<Url, String> {
    let mut u = endpoint(base, "api/v6/plan")?;
    u.query_pairs_mut()
        .append_pair("fromPlace", &coords(from))
        .append_pair("toPlace", &coords(to))
        .append_pair(
            "time",
            &slot.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        )
        .append_pair("searchWindow", &SLOT_SECS.to_string())
        .append_pair("directModes", "WALK,BIKE,CAR")
        .append_pair("maxDirectTime", &MAX_DIRECT_SECS.to_string())
        .append_pair("detailedLegs", "false")
        .append_pair("detailedTransfers", "false");
    Ok(u)
}

/// `/api/v1/geocode` for `text`, nearer `near` when given. Text with a
/// house number asks for addresses only: the server otherwise fills the
/// answer with bus stops on the same street.
pub fn geocode_url(
    base: &str,
    text: &str,
    near: Option<(f64, f64)>,
    language: Option<&str>,
) -> Result<Url, String> {
    let mut u = endpoint(base, "api/v1/geocode")?;
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("text", text.trim())
            .append_pair("numResults", "10");
        if text.chars().any(|c| c.is_ascii_digit()) && !wants_stop(text) {
            q.append_pair("type", "ADDRESS");
        }
        if let Some(p) = near {
            q.append_pair("place", &coords(p));
        }
        if let Some(l) = language.filter(|l| !l.trim().is_empty()) {
            q.append_pair("language", l.trim());
        }
    }
    Ok(u)
}

fn time(v: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(v.as_str()?)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn text(v: &Value) -> String {
    truncate_chars(&clean_name(v.as_str().unwrap_or_default()), MAX_NAME)
}

/// What riders call a vehicle of a MOTIS mode.
pub fn vehicle(mode: &str) -> &'static str {
    match mode {
        "BUS" => "bus",
        "COACH" => "coach",
        "TRAM" => "tram",
        "SUBWAY" | "METRO" => "metro",
        "FERRY" => "ferry",
        "AIRPLANE" => "flight",
        "HIGHSPEED_RAIL" => "high-speed train",
        "SUBURBAN" => "suburban train",
        "LONG_DISTANCE" | "NIGHT_RAIL" | "REGIONAL_RAIL" | "REGIONAL_FAST_RAIL" | "RAIL" => "train",
        "FUNICULAR" => "funicular",
        "AERIAL_LIFT" | "AREAL_LIFT" | "CABLE_CAR" => "cable car",
        "ODM" | "FLEX" => "on-demand bus",
        "RIDE_SHARING" => "shared ride",
        _ => "line",
    }
}

const STREET_MODES: [&str; 8] = [
    "WALK",
    "BIKE",
    "CAR",
    "RENTAL",
    "CAR_PARKING",
    "CAR_DROPOFF",
    "HGV",
    "DEBUG_BUS_ROUTE",
];

fn direct(it: &Value) -> Option<(String, Direct)> {
    let legs = it["legs"].as_array()?;
    let mode = legs.first()?["mode"].as_str()?.to_string();
    let seconds = it["duration"].as_u64()?.min(u32::MAX as u64) as u32;
    let distance: f64 = legs.iter().filter_map(|l| l["distance"].as_f64()).sum();
    Some((
        mode,
        Direct {
            seconds,
            distance_m: (distance > 0.0).then_some(distance.round() as u32),
        },
    ))
}

/// "metro MEB", "high-speed train FR 9624", "bus" for one leg.
fn line_of(leg: &Value) -> String {
    let mode = leg["mode"].as_str().unwrap_or_default();
    let name = [
        &leg["displayName"],
        &leg["routeShortName"],
        &leg["tripShortName"],
    ]
    .into_iter()
    .map(text)
    .find(|n| !n.is_empty())
    .unwrap_or_default();
    let word = vehicle(mode);
    if name.is_empty() {
        word.to_string()
    } else if name.to_lowercase().starts_with(word) {
        name
    } else {
        format!("{word} {name}")
    }
}

fn transit(it: &Value) -> Option<TransitTrip> {
    let rides: Vec<&Value> = it["legs"]
        .as_array()?
        .iter()
        .filter(|l| {
            l["mode"]
                .as_str()
                .is_some_and(|m| !STREET_MODES.contains(&m))
        })
        .collect();
    let first = *rides.first()?;
    // The longest ride is the one people name the trip by.
    let main = rides
        .iter()
        .enumerate()
        .max_by_key(|(i, l)| (l["duration"].as_u64().unwrap_or(0), std::cmp::Reverse(*i)))
        .map(|(i, _)| i)
        .unwrap_or(0);
    let leave_at = time(&it["startTime"])?;
    let arrive_at = time(&it["endTime"])?;
    let seconds = it["duration"]
        .as_u64()
        .map(|d| d.min(u32::MAX as u64) as u32)
        .unwrap_or_else(|| (arrive_at - leave_at).num_seconds().max(0) as u32);
    Some(TransitTrip {
        info: TransitInfo {
            leave_at,
            arrive_at,
            line: line_of(first),
            from_stop: text(&first["from"]["name"]),
            board_at: time(&first["startTime"]),
            main_line: (main > 0).then(|| line_of(rides[main])),
            changes: it["transfers"].as_u64().unwrap_or(0).min(20) as u32,
        },
        seconds,
    })
}

/// Reads a `/plan` answer.
pub fn parse_plan(body: &str) -> Result<Planned, String> {
    let v: Value =
        serde_json::from_str(body).map_err(|_| "the router did not answer JSON".to_string())?;
    if let Some(e) = v["error"].as_str() {
        return Err(truncate_chars(&clean_name(e), 160));
    }
    let mut out = Planned::default();
    for it in v["direct"].as_array().into_iter().flatten() {
        let Some((mode, d)) = direct(it) else {
            continue;
        };
        let slot = match mode.as_str() {
            "WALK" => &mut out.walk,
            "BIKE" => &mut out.bike,
            "CAR" => &mut out.car,
            _ => continue,
        };
        if slot.is_none_or(|s| d.seconds < s.seconds) {
            *slot = Some(d);
        }
    }
    out.transit = v["itineraries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(transit)
        .take(20)
        .collect();
    Ok(out)
}

/// Words that ask for a stop rather than an address.
const STOP_WORDS: &[&str] = &[
    "station",
    "stop",
    "stazione",
    "fermata",
    "metro",
    "bahnhof",
    "haltestelle",
    "gare",
    "arret",
    "estacion",
    "parada",
    "airport",
    "aeroporto",
    "flughafen",
];

/// Sort key of a geocoder match, lower first: not the name asked for, not
/// in the town asked for, far from home, a stop, 10 km steps from home.
type Rank = (bool, bool, bool, bool, u32);

fn wants_stop(query: &str) -> bool {
    fold_words(query)
        .iter()
        .any(|w| STOP_WORDS.contains(&w.as_str()))
}

/// Matches further than this from `near` go after the ones close by.
const NEAR_M: f64 = 150_000.0;

/// What to send as the geocoder's text: without a leading English "the",
/// which the server matches literally ("The Colosseum" is in Japan).
pub fn geocode_text(query: &str) -> String {
    let q = query.trim();
    match q.get(..4) {
        Some(p) if p.eq_ignore_ascii_case("the ") => q[4..].trim().to_string(),
        _ => q.to_string(),
    }
}

/// Reads a `/geocode` answer for `query`, best match first. The server
/// often puts bus stops before addresses, the same name far away before
/// the one in town, and another street with the same house number, so:
/// matches with every word of the name asked for ("Via Nomentana" in
/// "Via Nomentana 20, Roma"), then in a town named after a comma, then
/// within 150 km of `near`, then addresses and places before stops unless
/// the query asks for a stop, then nearer first.
pub fn parse_geocode(
    body: &str,
    query: &str,
    near: Option<(f64, f64)>,
) -> Result<Vec<GeoMatch>, String> {
    let v: Value =
        serde_json::from_str(body).map_err(|_| "the router did not answer JSON".to_string())?;
    if let Some(e) = v["error"].as_str() {
        return Err(truncate_chars(&clean_name(e), 160));
    }
    let wants_stop = wants_stop(query);
    let towns: Vec<Vec<String>> = query
        .split(',')
        .skip(1)
        .map(fold_words)
        .filter(|p| !p.is_empty())
        .collect();
    let wanted: Vec<String> = fold_words(query.split(',').next().unwrap_or_default())
        .into_iter()
        .filter(|w| !w.chars().any(|c| c.is_ascii_digit()))
        .collect();
    let mut ranked: Vec<(Rank, usize, GeoMatch)> = Vec::new();
    for (i, m) in v.as_array().into_iter().flatten().enumerate() {
        let (Some(lat), Some(lon)) = (m["lat"].as_f64(), m["lon"].as_f64()) else {
            continue;
        };
        if !(lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0) {
            continue;
        }
        let name = text(&m["name"]);
        if name.is_empty() {
            continue;
        }
        let areas = m["areas"].as_array().cloned().unwrap_or_default();
        let in_town = areas
            .iter()
            .any(|a| towns.contains(&fold_words(a["name"].as_str().unwrap_or_default())));
        let stop = m["type"].as_str() == Some("STOP") && !wants_stop;
        let dist = near.map(|(a, o)| crate::geo::haversine_m(a, o, lat, lon));
        let far = dist.is_some_and(|d| d > NEAR_M);
        // 10 km steps, so the server's order still counts within a town.
        let step = dist.map(|d| (d / 10_000.0) as u32).unwrap_or(0);
        let mut said = fold_words(m["name"].as_str().unwrap_or_default());
        said.extend(fold_words(m["street"].as_str().unwrap_or_default()));
        let named = wanted.iter().all(|w| said.contains(w));
        let street = [text(&m["street"]), text(&m["houseNumber"])]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let area = areas
            .iter()
            .find(|a| a["default"].as_bool() == Some(true))
            .map(|a| text(&a["name"]))
            .unwrap_or_default();
        let mut lines: Vec<String> = Vec::new();
        for p in [street, area] {
            if !p.is_empty() && !lines.contains(&p) && p != name {
                lines.push(p);
            }
        }
        let found = GeoMatch {
            address: if lines.is_empty() {
                name.clone()
            } else {
                format!("{name}, {}", lines.join(", "))
            },
            name,
            lat,
            lon,
            kind: text(&m["type"]),
        };
        ranked.push(((!named, !in_town, far, stop, step), i, found));
    }
    ranked.sort_by_key(|r| (r.0, r.1));
    Ok(ranked.into_iter().map(|r| r.2).collect())
}
