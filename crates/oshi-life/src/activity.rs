use chrono::{DateTime, NaiveDate, Utc};
use oshi_core::ids::ActivityId;
use oshi_core::week::{WeekBlock, WindowLength};
use serde::{Deserialize, Serialize};

pub use oshi_core::activity::Activity;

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
    /// Part of one of her activities, which takes the place of the plan here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned: Option<PlannedRef>,
    /// Part of a block of her week. Blocks with neither this nor
    /// `planned` were generated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<FixedRef>,
}

/// The block of her week a stretch of the plan comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixedRef {
    /// Block id in `character.week`.
    pub id: String,
    pub title: String,
    /// On the way there or back.
    #[serde(default)]
    pub travel: bool,
    /// Novel mode scene she is in, when the block names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    /// Place the block is at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// How long her availability windows last here.
    #[serde(default, skip_serializing_if = "WindowLength::is_normal")]
    pub window: WindowLength,
}

impl FixedRef {
    pub fn of(b: &WeekBlock, travel: bool) -> Self {
        Self {
            id: b.id.clone(),
            title: b.title.clone(),
            travel,
            scene: (!travel).then(|| b.scene.clone()).flatten(),
            place: (!travel).then(|| b.place.clone()).flatten(),
            window: b.window,
        }
    }
}

/// Which activity a block belongs to, and which part of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedRef {
    pub id: ActivityId,
    pub title: String,
    /// Index in the activity's steps; `None` for free time between them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<usize>,
    /// On the way there or back.
    #[serde(default)]
    pub travel: bool,
    /// Novel mode scene she is in, when the activity names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    /// Out somewhere with no scene, or on the way: away in novel mode.
    #[serde(default)]
    pub away: bool,
    /// One of her own events.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub event: bool,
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
