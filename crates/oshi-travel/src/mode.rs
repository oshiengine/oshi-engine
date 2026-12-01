//! Ways to travel and which ones someone has.

use oshi_core::character::TravelMeans;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Walk,
    Bike,
    /// A motorbike or a scooter.
    Motorbike,
    Car,
    /// Bus, tram, metro, trains, ferries, planes: whatever the timetables have.
    Transit,
    Taxi,
}

impl Mode {
    pub const ALL: [Mode; 6] = [
        Mode::Walk,
        Mode::Bike,
        Mode::Motorbike,
        Mode::Car,
        Mode::Transit,
        Mode::Taxi,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Walk => "walk",
            Mode::Bike => "bike",
            Mode::Motorbike => "motorbike",
            Mode::Car => "car",
            Mode::Transit => "transit",
            Mode::Taxi => "taxi",
        }
    }

    /// How she would say it: "on foot", "by bus or train".
    pub fn phrase(self) -> &'static str {
        match self {
            Mode::Walk => "on foot",
            Mode::Bike => "by bike",
            Mode::Motorbike => "by scooter",
            Mode::Car => "by car",
            Mode::Transit => "by public transport",
            Mode::Taxi => "by taxi",
        }
    }

    /// A mode from a name or a common word for it ("foot", "bus", "scooter").
    pub fn parse(s: &str) -> Option<Mode> {
        let s = s.trim().to_lowercase();
        let s = s.trim_start_matches("by ").trim_start_matches("on ").trim();
        Some(match s {
            "walk" | "walking" | "foot" | "on foot" | "feet" => Mode::Walk,
            "bike" | "bicycle" | "cycling" | "cycle" => Mode::Bike,
            "motorbike" | "motorcycle" | "scooter" | "moped" | "vespa" => Mode::Motorbike,
            "car" | "drive" | "driving" => Mode::Car,
            "transit"
            | "public transport"
            | "public transportation"
            | "bus"
            | "tram"
            | "metro"
            | "subway"
            | "underground"
            | "train"
            | "plane"
            | "flight"
            | "ferry" => Mode::Transit,
            "taxi" | "cab" | "uber" => Mode::Taxi,
            _ => return None,
        })
    }
}

impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The modes someone with `means` can use. Walking, public transport and
/// taxis are always there.
pub fn available(means: &TravelMeans) -> Vec<Mode> {
    Mode::ALL
        .into_iter()
        .filter(|m| match m {
            Mode::Bike => means.bike,
            Mode::Car => means.car,
            Mode::Motorbike => means.motorbike,
            _ => true,
        })
        .collect()
}

/// One short sentence on how she gets around, for her prompt.
pub fn means_sentence(means: &TravelMeans) -> String {
    let mut own = Vec::new();
    if means.car {
        own.push("a car");
    }
    if means.motorbike {
        own.push("a scooter");
    }
    if means.bike {
        own.push("a bike");
    }
    let usual = if means.car {
        "You usually drive"
    } else if means.motorbike {
        "You usually ride your scooter"
    } else if means.transit_pass {
        "You get around on foot and by public transport (you have a pass)"
    } else if means.bike {
        "You usually cycle"
    } else {
        "You get around on foot and by public transport"
    };
    match own.as_slice() {
        [] => format!("{usual}, and take a taxi when you need one."),
        [one] => format!("{usual}. You have {one}."),
        [rest @ .., last] => format!("{usual}. You have {} and {last}.", rest.join(", ")),
    }
}
