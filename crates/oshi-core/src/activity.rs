//! Kinds of things she does during a block of her day. The life simulation
//! plans with them, and the blocks of her week in the profile name one.

use serde::{Deserialize, Serialize};

/// What she is doing during a block of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    Sleep,
    MorningRoutine,
    Commute,
    Work,
    Study,
    Meal,
    Chores,
    Exercise,
    Hobby,
    Social,
    Free,
    WindDown,
    /// Shopping, the post office, a doctor's appointment.
    Errand,
    /// Going out: cinema, a museum, a concert, a walk in town.
    Outing,
}

impl Activity {
    pub const ALL: [Activity; 14] = [
        Activity::Sleep,
        Activity::MorningRoutine,
        Activity::Commute,
        Activity::Work,
        Activity::Study,
        Activity::Meal,
        Activity::Chores,
        Activity::Exercise,
        Activity::Hobby,
        Activity::Social,
        Activity::Free,
        Activity::WindDown,
        Activity::Errand,
        Activity::Outing,
    ];

    /// Name as written in config and scenes, e.g. `morning_routine`.
    pub fn as_str(self) -> &'static str {
        match self {
            Activity::Sleep => "sleep",
            Activity::MorningRoutine => "morning_routine",
            Activity::Commute => "commute",
            Activity::Work => "work",
            Activity::Study => "study",
            Activity::Meal => "meal",
            Activity::Chores => "chores",
            Activity::Exercise => "exercise",
            Activity::Hobby => "hobby",
            Activity::Social => "social",
            Activity::Free => "free",
            Activity::WindDown => "wind_down",
            Activity::Errand => "errand",
            Activity::Outing => "outing",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == s.trim())
    }

    /// Generic label, e.g. "at work".
    pub fn label(self) -> &'static str {
        match self {
            Activity::Sleep => "sleeping",
            Activity::MorningRoutine => "getting ready",
            Activity::Commute => "commuting",
            Activity::Work => "at work",
            Activity::Study => "studying",
            Activity::Meal => "eating",
            Activity::Chores => "doing chores",
            Activity::Exercise => "working out",
            Activity::Hobby => "on a hobby",
            Activity::Social => "out with friends",
            Activity::Free => "free time",
            Activity::WindDown => "winding down",
            Activity::Errand => "running errands",
            Activity::Outing => "out",
        }
    }

    /// How reachable she is by phone, `0.0..=1.0`. Work uses the
    /// occupation's `phone_at_work` instead, and a block of her week its
    /// own `phone`.
    pub fn base_availability(self) -> f32 {
        match self {
            Activity::Sleep => 0.0,
            Activity::MorningRoutine => 0.3,
            Activity::Commute => 0.5,
            Activity::Work => 0.3,
            Activity::Study => 0.3,
            Activity::Meal => 0.4,
            Activity::Chores => 0.5,
            Activity::Exercise => 0.1,
            Activity::Hobby => 0.6,
            Activity::Social => 0.3,
            Activity::Free => 0.9,
            Activity::WindDown => 0.8,
            Activity::Errand => 0.5,
            Activity::Outing => 0.3,
        }
    }
}
