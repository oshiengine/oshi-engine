//! Places: real ones with coordinates, and made-up ones drawn on a board
//! in metres. Novel mode scenes point at a place with their `place` field.

use oshi_core::ids::ContactId;
use oshi_core::text::{fold_words, is_slug};
use oshi_core::{Error, Result};
use serde::{Deserialize, Serialize};

const MAX_NAME: usize = 80;
const MAX_ADDRESS: usize = 200;
/// The board reaches 1000 km each way from its centre.
const MAX_BOARD_M: f64 = 1_000_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceKind {
    /// On the map, with coordinates.
    #[default]
    Real,
    /// Made up by the owner, on the board.
    Fictional,
}

impl PlaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PlaceKind::Real => "real",
            PlaceKind::Fictional => "fictional",
        }
    }
}

/// What a place is to her: home or work. With `contact` set, home is that
/// person's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceRole {
    Home,
    Work,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: PlaceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<PlaceRole>,
    /// The person who lives here, for a home that is not hers. Files from
    /// before contacts say `user`; a user's contact has the same id.
    #[serde(default, alias = "user", skip_serializing_if = "Option::is_none")]
    pub contact: Option<ContactId>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
    /// Board position in metres, x to the east and y to the south.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    /// Made by the engine from an address she was told.
    #[serde(default)]
    pub learned: bool,
}

/// Where a place is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Point {
    Geo { lat: f64, lon: f64 },
    Board { x: f64, y: f64 },
}

impl Place {
    pub fn point(&self) -> Option<Point> {
        match self.kind {
            PlaceKind::Real => Some(Point::Geo {
                lat: self.lat?,
                lon: self.lon?,
            }),
            PlaceKind::Fictional => Some(Point::Board {
                x: self.x?,
                y: self.y?,
            }),
        }
    }

    /// Her home (not someone else's).
    pub fn is_her(&self, role: PlaceRole) -> bool {
        self.role == Some(role) && self.contact.is_none()
    }

    pub fn validate(&self) -> Result<()> {
        if !is_slug(&self.id) {
            return Err(Error::invalid(format!(
                "place id `{}` must be lowercase letters, digits and -, at most 40",
                self.id
            )));
        }
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return Err(Error::invalid(format!(
                "place name must have 1 to {MAX_NAME} characters"
            )));
        }
        if self.address.chars().count() > MAX_ADDRESS {
            return Err(Error::invalid(format!(
                "place address is longer than {MAX_ADDRESS} characters"
            )));
        }
        let ok = |v: Option<f64>, max: f64| v.is_some_and(|v| v.is_finite() && v.abs() <= max);
        match self.kind {
            PlaceKind::Real => {
                if !ok(self.lat, 90.0) || !ok(self.lon, 180.0) {
                    return Err(Error::invalid(
                        "a real place needs lat (-90 to 90) and lon (-180 to 180)",
                    ));
                }
            }
            PlaceKind::Fictional => {
                if !ok(self.x, MAX_BOARD_M) || !ok(self.y, MAX_BOARD_M) {
                    return Err(Error::invalid(
                        "a made-up place needs x and y in metres, at most 1000 km from the centre",
                    ));
                }
            }
        }
        if self.contact.is_some() && self.role != Some(PlaceRole::Home) {
            return Err(Error::invalid(
                "a place can belong to a person only as their home",
            ));
        }
        Ok(())
    }

    /// The place in a few words for her: "Home (Via Nomentana 20, Roma)".
    pub fn label(&self) -> String {
        let addr = self.address.trim();
        if addr.is_empty() || fold_words(addr) == fold_words(&self.name) {
            self.name.clone()
        } else {
            format!("{} ({addr})", self.name)
        }
    }
}

/// Words that do not tell places apart.
const FILLER: &[&str] = &[
    "the", "a", "an", "my", "your", "our", "their", "to", "at", "of", "in", "on", "il", "lo", "la",
    "le", "i", "gli", "l", "di", "del", "della", "dei", "al", "alla", "da", "s",
];

fn key_words(s: &str) -> Vec<String> {
    fold_words(s)
        .into_iter()
        .filter(|w| !FILLER.contains(&w.as_str()))
        .collect()
}

/// Her home or work by the usual words ("home", "my place", "the office").
pub fn role_of(text: &str) -> Option<PlaceRole> {
    let w = key_words(text);
    let w: Vec<&str> = w.iter().map(String::as_str).collect();
    match w.as_slice() {
        ["home"] | ["house"] | ["place"] | ["flat"] | ["apartment"] | ["casa"] => {
            Some(PlaceRole::Home)
        }
        ["work"] | ["office"] | ["job"] | ["workplace"] | ["lavoro"] | ["ufficio"] => {
            Some(PlaceRole::Work)
        }
        _ => None,
    }
}

/// The name in "Ana's place", "Ana's home" or "Ana's".
pub fn possessive_home(text: &str) -> Option<String> {
    let t = text.trim();
    let (name, rest) = t.split_once("'s").or_else(|| t.split_once("’s"))?;
    let rest = fold_words(rest);
    let homey = rest.is_empty()
        || rest.iter().all(|w| {
            matches!(
                w.as_str(),
                "home" | "place" | "house" | "flat" | "apartment" | "casa"
            )
        });
    let name = name.trim().trim_start_matches("to ").trim();
    (homey && !name.is_empty()).then(|| name.to_string())
}

/// The place `text` names by its id or every word of its name.
pub fn find_by_name<'a>(places: &'a [Place], text: &str) -> Option<&'a Place> {
    let t = text.trim().to_lowercase();
    if let Some(p) = places.iter().find(|p| p.id == t) {
        return Some(p);
    }
    let said = key_words(text);
    places
        .iter()
        .filter_map(|p| {
            let n = key_words(&p.name);
            (!n.is_empty() && n.iter().all(|w| said.contains(w))).then_some((n.len(), p))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, p)| p)
}

/// The place `text` names: its id, every word of its name, or, failing
/// that, a text whose words are all in the place's name or address.
pub fn find<'a>(places: &'a [Place], text: &str) -> Option<&'a Place> {
    if let Some(p) = find_by_name(places, text) {
        return Some(p);
    }
    let said = key_words(text);
    if said.is_empty() {
        return None;
    }
    places.iter().find(|p| {
        let mut all = key_words(&p.name);
        all.extend(key_words(&p.address));
        said.iter().all(|w| all.contains(w))
    })
}
