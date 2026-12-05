//! Places and how long it takes to get between them.
//!
//! A place is real (coordinates, routed through a MOTIS server on
//! OpenStreetMap data and open timetables) or made up (a point on a board
//! in metres, worked out from the distance with no network). A trip between
//! a real and a made-up place does not exist.
//!
//! This crate holds the parts that need no network and no storage: places
//! and how text names them, modes and who has which, distance math and
//! estimates, MOTIS URLs and answers, the kept-plan format and the daily
//! request count, choosing a way and the text her tool returns. The engine
//! (`oshi-runtime`, `travel.rs`) does the requests and keeps the data.

pub mod cache;
pub mod geo;
pub mod mode;
pub mod motis;
pub mod place;
pub mod route;

pub use mode::{Mode, available, means_sentence};
pub use place::{Place, PlaceKind, PlaceRole, Point};
pub use route::{Endpoint, Journey, RouteOption, Source, TransitInfo};

/// Why a trip cannot be worked out. Each has a sentence she can repeat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TravelError {
    /// Nothing by that name, and it could not be looked up.
    Unknown { place: String, why: String },
    /// One place is real and the other is not.
    Worlds { from: String, to: String },
    /// Both ends are the same place.
    Same(String),
    /// No starting point: no home and nothing else given.
    NoStart,
    /// Someone she knows whose home she does not know, or may not share
    /// with the person asking.
    Home(String),
}

impl TravelError {
    /// What she is told.
    pub fn sentence(&self) -> String {
        match self {
            TravelError::Unknown { place, why } => {
                format!("You do not know where \"{place}\" is{why}. Ask where it is.")
            }
            TravelError::Worlds { from, to } => format!(
                "There is no way to get from {from} to {to}: one of them is in the real world and the other is not."
            ),
            TravelError::Same(p) => format!("Both are {p}; there is no trip to make."),
            TravelError::NoStart => {
                "You do not know where you would start from. Say where from.".into()
            }
            TravelError::Home(name) => {
                format!("You do not know where {name} lives, so you cannot work out the way there.")
            }
        }
    }
}

impl std::fmt::Display for TravelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.sentence())
    }
}

impl std::error::Error for TravelError {}
