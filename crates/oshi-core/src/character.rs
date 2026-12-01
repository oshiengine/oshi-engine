//! Structured facts about the character. Free-form personality lives in the
//! personality prompt file; this profile feeds the algorithms (life
//! simulation, stance timers, channel preference).

use std::fmt;
use std::str::FromStr;

use chrono::{Datelike, NaiveDate, Weekday};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Error;
use crate::week::WeekBlock;

/// Wall-clock time of day, written as `"HH:MM"` in config files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClockTime {
    pub hour: u8,
    pub minute: u8,
}

impl ClockTime {
    pub const fn new(hour: u8, minute: u8) -> Self {
        Self { hour, minute }
    }

    pub fn minutes(self) -> u32 {
        self.hour as u32 * 60 + self.minute as u32
    }

    pub fn from_minutes(m: u32) -> Self {
        let m = m % (24 * 60);
        Self {
            hour: (m / 60) as u8,
            minute: (m % 60) as u8,
        }
    }
}

impl fmt::Display for ClockTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

impl FromStr for ClockTime {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (h, m) = s
            .trim()
            .split_once(':')
            .ok_or_else(|| Error::invalid(format!("time `{s}` must be HH:MM")))?;
        let hour: u8 = h
            .parse()
            .map_err(|_| Error::invalid(format!("bad hour in `{s}`")))?;
        let minute: u8 = m
            .parse()
            .map_err(|_| Error::invalid(format!("bad minute in `{s}`")))?;
        if hour > 23 || minute > 59 {
            return Err(Error::invalid(format!("time `{s}` out of range")));
        }
        Ok(Self { hour, minute })
    }
}

impl Serialize for ClockTime {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ClockTime {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OccupationKind {
    Student,
    #[default]
    Office,
    Remote,
    Shift,
    Freelance,
    Creative,
    Unemployed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Occupation {
    pub kind: OccupationKind,
    /// Free text, e.g. "barista" or "second year design student".
    pub title: String,
    pub work_days: Vec<Weekday>,
    pub start: ClockTime,
    pub end: ClockTime,
    pub commute_minutes: u32,
    /// How often she checks her phone at work, `0.0..=1.0`.
    pub phone_at_work: f32,
}

impl Default for Occupation {
    fn default() -> Self {
        Self {
            kind: OccupationKind::Office,
            title: String::new(),
            work_days: vec![
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri,
            ],
            start: ClockTime::new(9, 0),
            end: ClockTime::new(17, 30),
            commute_minutes: 30,
            phone_at_work: 0.3,
        }
    }
}

/// What she has to get around with. Walking and taxis are always there,
/// and so is public transport (she can buy a ticket); a pass makes it her
/// usual way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TravelMeans {
    pub bike: bool,
    pub car: bool,
    /// A motorbike or a scooter.
    pub motorbike: bool,
    pub transit_pass: bool,
}

impl Default for TravelMeans {
    fn default() -> Self {
        Self {
            bike: false,
            car: false,
            motorbike: false,
            transit_pass: true,
        }
    }
}

impl TravelMeans {
    /// Someone with no vehicle and no pass.
    pub const ON_FOOT: TravelMeans = TravelMeans {
        bike: false,
        car: false,
        motorbike: false,
        transit_pass: false,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Chronotype {
    Early,
    #[default]
    Intermediate,
    Night,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CharacterProfile {
    pub name: String,
    pub birth_date: Option<NaiveDate>,
    /// Used when `birth_date` is not set.
    pub age: Option<u32>,
    pub gender: Option<String>,
    /// IANA time zone the character lives in.
    pub timezone: String,
    pub occupation: Occupation,
    pub chronotype: Chronotype,
    /// `0.0` introvert, `1.0` very social. Affects initiative and online time.
    pub sociability: f32,
    /// `0.0` easily persuaded, `1.0` very stubborn. Scales stance lock timers.
    pub stubbornness: f32,
    /// `0.0` stoic, `1.0` emotionally volatile.
    pub volatility: f32,
    /// Platforms she likes to write on, most preferred first.
    pub preferred_platforms: Vec<String>,
    pub hobbies: Vec<String>,
    /// Vehicles and the transit pass she has.
    pub travel: TravelMeans,
    /// Seed for the deterministic life simulation. Change it to reshuffle her habits.
    pub seed: u64,
    /// Her week as blocks. `None`: planned from `occupation`, as before
    /// there were blocks. Saved whole; a list from env is one value.
    pub week: Option<Vec<WeekBlock>>,
}

impl Default for CharacterProfile {
    fn default() -> Self {
        Self {
            name: "Oshi".into(),
            birth_date: None,
            age: Some(24),
            gender: None,
            timezone: "UTC".into(),
            occupation: Occupation::default(),
            chronotype: Chronotype::default(),
            sociability: 0.6,
            stubbornness: 0.5,
            volatility: 0.5,
            preferred_platforms: vec!["telegram".into(), "webchat".into()],
            hobbies: Vec::new(),
            travel: TravelMeans::default(),
            seed: 1,
            week: None,
        }
    }
}

impl CharacterProfile {
    /// Age at the given date, from `birth_date` when available.
    pub fn age_at(&self, today: NaiveDate) -> u32 {
        if let Some(b) = self.birth_date {
            let mut age = today.year() - b.year();
            if (today.month(), today.day()) < (b.month(), b.day()) {
                age -= 1;
            }
            return age.max(0) as u32;
        }
        self.age.unwrap_or(24)
    }

    pub fn tz(&self) -> chrono_tz::Tz {
        self.timezone.parse().unwrap_or(chrono_tz::UTC)
    }

    /// Her week: the blocks the owner set, or the ones `occupation`
    /// stands for when none were saved.
    pub fn effective_week(&self, today: NaiveDate) -> Vec<WeekBlock> {
        match &self.week {
            Some(w) => w.clone(),
            None => crate::week::from_occupation(&self.occupation, self.seed, today),
        }
    }

    /// Rank of a platform in her preferences, lower is better.
    pub fn platform_rank(&self, platform: &str) -> usize {
        self.preferred_platforms
            .iter()
            .position(|p| p.eq_ignore_ascii_case(platform))
            .unwrap_or(self.preferred_platforms.len())
    }
}
