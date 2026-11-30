use chrono::{DateTime, NaiveDate, Utc};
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
}

impl Activity {
    pub const ALL: [Activity; 12] = [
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
        }
    }

    /// How reachable she is by phone, `0.0..=1.0`. Work uses the
    /// occupation's `phone_at_work` instead; see [`crate::LifeSim::day_plan`].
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
        }
    }
}

/// One stretch of the day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub activity: Activity,
    /// Specific label, e.g. "lunch break", "at the gym" or a hobby name.
    pub label: String,
    /// How reachable she is by phone, `0.0..=1.0`.
    pub availability: f32,
}

impl Block {
    pub fn contains(&self, t: DateTime<Utc>) -> bool {
        self.start <= t && t < self.end
    }
}

/// Her plan for one local calendar day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DayPlan {
    /// Local date.
    pub date: NaiveDate,
    pub timezone: String,
    /// Contiguous and sorted, from local midnight to the next local midnight.
    pub blocks: Vec<Block>,
}

impl DayPlan {
    pub fn start(&self) -> Option<DateTime<Utc>> {
        self.blocks.first().map(|b| b.start)
    }

    pub fn end(&self) -> Option<DateTime<Utc>> {
        self.blocks.last().map(|b| b.end)
    }

    pub fn block_at(&self, t: DateTime<Utc>) -> Option<&Block> {
        self.blocks.iter().find(|b| b.contains(t))
    }
}
