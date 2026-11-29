use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Season {
    Spring,
    Summer,
    Autumn,
    Winter,
}

impl Season {
    pub fn as_str(self) -> &'static str {
        match self {
            Season::Spring => "spring",
            Season::Summer => "summer",
            Season::Autumn => "autumn",
            Season::Winter => "winter",
        }
    }
}

/// Time zones south of the equator with clear seasons.
const SOUTHERN: &[&str] = &[
    "Australia/",
    "Antarctica/",
    "Pacific/Auckland",
    "Pacific/Chatham",
    "Pacific/Fiji",
    "Pacific/Tongatapu",
    "Pacific/Noumea",
    "Pacific/Norfolk",
    "NZ",
    "America/Sao_Paulo",
    "America/Argentina/",
    "America/Buenos_Aires",
    "America/Cordoba",
    "America/Mendoza",
    "America/Santiago",
    "America/Punta_Arenas",
    "America/Montevideo",
    "America/Asuncion",
    "Brazil/",
    "Chile/",
    "Atlantic/Stanley",
    "Africa/Johannesburg",
    "Africa/Maputo",
    "Africa/Windhoek",
    "Africa/Gaborone",
    "Africa/Maseru",
    "Africa/Mbabane",
    "Africa/Harare",
    "Indian/Mauritius",
    "Indian/Reunion",
];

/// Meteorological season (Mar-May spring and so on), flipped for southern
/// hemisphere time zones.
pub fn season(date: NaiveDate, tz: &str) -> Season {
    let north = match date.month() {
        3..=5 => Season::Spring,
        6..=8 => Season::Summer,
        9..=11 => Season::Autumn,
        _ => Season::Winter,
    };
    let tz = tz.trim();
    let south = SOUTHERN.iter().any(|p| {
        if p.ends_with('/') {
            tz.starts_with(p)
        } else {
            tz == *p
        }
    });
    if !south {
        return north;
    }
    match north {
        Season::Spring => Season::Autumn,
        Season::Summer => Season::Winter,
        Season::Autumn => Season::Spring,
        Season::Winter => Season::Summer,
    }
}
