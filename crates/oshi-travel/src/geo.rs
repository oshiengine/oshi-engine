//! Distances and travel times worked out without a router: from the board
//! for made-up places, and as a rough guess for real ones when no route
//! can be looked up.
//!
//! The path is the straight line times [`DETOUR`]. Then, per mode:
//!
//! - walk: 4.8 km/h;
//! - bike: 15 km/h, plus 2 minutes to unlock and park;
//! - car: 25 km/h in town rising towards 80 km/h on long trips
//!   (`25 + 55 * (1 - e^(-km/30))`), plus 6 minutes to park;
//! - taxi: the car's speed, plus 6 minutes waiting for it;
//! - scooter: 10% faster than a car, plus 3 minutes to park;
//! - public transport: from 1 km in a straight line only, 18 km/h rising
//!   towards 100 km/h for trains (`18 + 82 * (1 - e^(-km/60))`), plus 12
//!   minutes to reach the stop, wait and walk from the last one.

use crate::mode::Mode;
use crate::place::Point;

/// Real paths are longer than the straight line.
pub const DETOUR: f64 = 1.3;
const EARTH_RADIUS_M: f64 = 6_371_000.0;

/// Minutes added to routed times: parking, waiting for a taxi, locking a bike.
pub const PARK_CAR_MIN: f64 = 6.0;
pub const TAXI_WAIT_MIN: f64 = 6.0;
pub const PARK_SCOOTER_MIN: f64 = 3.0;
pub const LOCK_BIKE_MIN: f64 = 2.0;
/// Routers give free-flow driving times; town traffic is slower.
pub const TRAFFIC: f64 = 1.2;
/// Public transport is not offered for shorter trips in a straight line.
pub const TRANSIT_MIN_M: f64 = 1000.0;

/// Great-circle distance in metres.
pub fn haversine_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = (lat2 - lat1).to_radians();
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_M * a.sqrt().asin()
}

/// Straight-line metres between two points of the same kind. `None` when
/// one is on the map and the other on the board.
pub fn straight_m(a: Point, b: Point) -> Option<f64> {
    match (a, b) {
        (Point::Geo { lat: a1, lon: o1 }, Point::Geo { lat: a2, lon: o2 }) => {
            Some(haversine_m(a1, o1, a2, o2))
        }
        (Point::Board { x: x1, y: y1 }, Point::Board { x: x2, y: y2 }) => {
            Some(((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt())
        }
        _ => None,
    }
}

fn car_kmh(path_km: f64) -> f64 {
    25.0 + 55.0 * (1.0 - (-path_km / 30.0).exp())
}

fn transit_kmh(path_km: f64) -> f64 {
    18.0 + 82.0 * (1.0 - (-path_km / 60.0).exp())
}

/// Door-to-door minutes by `mode` for `straight` metres in a straight
/// line. `None` for public transport over less than [`TRANSIT_MIN_M`].
pub fn estimate_minutes(mode: Mode, straight: f64) -> Option<u32> {
    let km = straight.max(0.0) * DETOUR / 1000.0;
    let at = |kmh: f64| km / kmh * 60.0;
    let min = match mode {
        Mode::Walk => at(4.8),
        Mode::Bike => at(15.0) + LOCK_BIKE_MIN,
        Mode::Car => at(car_kmh(km)) + PARK_CAR_MIN,
        Mode::Taxi => at(car_kmh(km)) + TAXI_WAIT_MIN,
        Mode::Motorbike => at(car_kmh(km) * 1.1) + PARK_SCOOTER_MIN,
        Mode::Transit if straight < TRANSIT_MIN_M => return None,
        Mode::Transit => at(transit_kmh(km)) + 12.0,
    };
    Some(round_min(min))
}

/// Whole minutes, at least one.
pub fn round_min(min: f64) -> u32 {
    min.ceil().max(1.0).min(u32::MAX as f64) as u32
}

/// Path metres for a straight line, as shown with an estimate.
pub fn path_m(straight: f64) -> u32 {
    (straight.max(0.0) * DETOUR).round() as u32
}
