//! Her week: the blocks the owner sets in the Character view, kept in
//! `character.week`. Reading it, saving the whole list or one block,
//! presets, the prompt of the block she is in, and a preview of the
//! plans a week gives.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use oshi_core::Result;
use oshi_core::activity::Activity;
use oshi_core::ids::ActivityId;
use oshi_core::text::truncate_chars;
use oshi_core::week::{self, Preset, WeekBlock};
use oshi_life::{Block, BlockOn, LifeSim};
use oshi_travel::PlaceRole;
use serde::Serialize;

use crate::Engine;

/// Longest block prompt she reads.
const MAX_PROMPT_CHARS: usize = 600;
/// Days a preview covers at most.
pub const MAX_PREVIEW_DAYS: u32 = 31;
/// How far from today a preview may start, so date math stays in range.
const MAX_PREVIEW_YEARS: i64 = 10;

/// Her week as the settings UI and the CLI see it.
#[derive(Debug, Clone, Serialize)]
pub struct WeekView {
    pub blocks: Vec<WeekBlock>,
    /// The owner saved a week. Otherwise the blocks stand for
    /// `character.occupation` and are not stored yet.
    pub custom: bool,
    /// The env variable the week comes from, when it does.
    pub locked: Option<String>,
}

/// What a save did.
#[derive(Debug, Clone, Serialize)]
pub struct WeekSaved {
    #[serde(flatten)]
    pub week: WeekView,
    pub locked_ignored: Vec<String>,
    /// Blocks a save added, for a preset.
    pub added: Vec<String>,
    /// Commutes that could not be worked out, scenes or places that do not exist.
    pub notes: Vec<String>,
}

/// Where a stretch of a plan comes from.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    /// A block of her week.
    Fixed { id: String },
    /// One of her activities.
    Activity { id: ActivityId },
    /// The generator, and what it went by.
    Generated { from: &'static str },
}

/// What made a block of her plan.
pub fn source_of(b: &Block) -> Source {
    if let Some(p) = &b.planned {
        return Source::Activity { id: p.id };
    }
    if let Some(f) = &b.fixed {
        return Source::Fixed { id: f.id.clone() };
    }
    let from = match b.activity {
        Activity::Sleep => "sleep",
        Activity::MorningRoutine | Activity::WindDown => "routine",
        Activity::Meal => "meals",
        Activity::Social if b.label.contains("Christmas") || b.label.contains("New Year") => {
            "holiday"
        }
        Activity::Social => "evenings",
        Activity::Exercise => "exercise",
        Activity::Hobby => "hobbies",
        Activity::Chores => "chores",
        Activity::Work | Activity::Study | Activity::Commute => "occupation",
        Activity::Free | Activity::Errand | Activity::Outing => "free",
    };
    Source::Generated { from }
}

/// A block of a plan with where it comes from.
#[derive(Debug, Clone, Serialize)]
pub struct SourcedBlock {
    #[serde(flatten)]
    pub block: Block,
    pub source: Source,
}

/// One day of a preview.
#[derive(Debug, Clone, Serialize)]
pub struct PreviewDay {
    pub date: NaiveDate,
    /// The plan with her activities over it.
    pub blocks: Vec<SourcedBlock>,
    /// What became of each block of the week that falls on the day.
    pub week: Vec<BlockOn>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WeekPreview {
    pub from: NaiveDate,
    pub today: NaiveDate,
    pub timezone: String,
    pub blocks: Vec<WeekBlock>,
    pub custom: bool,
    pub days: Vec<PreviewDay>,
}

/// Owner text for the prompt: no template tokens, tool markup or
/// headings, on one line, short.
fn prompt_safe(s: &str) -> String {
    let flat = oshi_memory::sanitize::clean(s)
        .replace("{{", "{")
        .replace("}}", "}")
        .replace("##", "#")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    truncate_chars(&flat, MAX_PROMPT_CHARS)
}

/// Titles on one line; empty ids get one made from the title.
fn tidy(blocks: &mut [WeekBlock]) {
    for i in 0..blocks.len() {
        let title = blocks[i]
            .title
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        blocks[i].title = title.clone();
        blocks[i].break_label = blocks[i]
            .break_label
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        blocks[i].prompt = blocks[i].prompt.trim().to_string();
        for v in [
            &mut blocks[i].scene,
            &mut blocks[i].place,
            &mut blocks[i].of,
        ] {
            if v.as_deref().is_some_and(|s| s.trim().is_empty()) {
                *v = None;
            }
        }
        if blocks[i].id.trim().is_empty() {
            let others: Vec<WeekBlock> = blocks
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, b)| b.clone())
                .collect();
            blocks[i].id = week::free_id(&others, &title);
        }
    }
}

impl Engine {
    fn today(&self) -> NaiveDate {
        let tz = self.config().character.tz();
        self.now().with_timezone(&tz).date_naive()
    }

    /// Her week: the saved blocks, or the ones her occupation stands for.
    pub fn week(&self) -> WeekView {
        let cfg = self.config();
        let locked = self.locked_settings();
        WeekView {
            blocks: cfg.character.effective_week(self.today()),
            custom: cfg.character.week.is_some(),
            locked: locked
                .get("character.week")
                .or_else(|| locked.get("character"))
                .cloned(),
        }
    }

    /// The presets, with the rotation of shift work starting this week.
    pub fn week_presets(&self) -> Vec<Preset> {
        week::presets(self.today())
    }

    /// Saves the whole week. Empty ids get one from the title, commutes
    /// set to come from the place are worked out, and the list replaces
    /// the saved one. A week from env keeps its value.
    pub async fn save_week(&self, mut blocks: Vec<WeekBlock>) -> Result<WeekSaved> {
        tidy(&mut blocks);
        week::validate(&blocks)?;
        let notes = self.week_commutes(&mut blocks).await;
        let mut cfg = self.config();
        cfg.character.week = Some(blocks);
        let applied = self.apply_config(cfg).await?;
        Ok(WeekSaved {
            week: self.week(),
            locked_ignored: applied.locked_ignored,
            added: Vec::new(),
            notes,
        })
    }

    /// Forgets the saved week, so her occupation drives her days again.
    pub async fn reset_week(&self) -> Result<WeekSaved> {
        let mut cfg = self.config();
        cfg.character.week = None;
        let applied = self.apply_config(cfg).await?;
        Ok(WeekSaved {
            week: self.week(),
            locked_ignored: applied.locked_ignored,
            added: Vec::new(),
            notes: Vec::new(),
        })
    }

    /// Adds blocks to her week: `block`, or the blocks of `preset`.
    pub async fn add_week_blocks(&self, new: Vec<WeekBlock>) -> Result<WeekSaved> {
        let mut blocks = self.week().blocks;
        let mut added = Vec::new();
        for mut b in new {
            let wanted = if b.id.trim().is_empty() {
                b.title.clone()
            } else {
                b.id.clone()
            };
            b.id = week::free_id(&blocks, &wanted);
            added.push(b.id.clone());
            blocks.push(b);
        }
        let mut saved = self.save_week(blocks).await?;
        saved.added = added;
        Ok(saved)
    }

    /// Replaces one block; its id stays.
    pub async fn update_week_block(&self, id: &str, mut block: WeekBlock) -> Result<WeekSaved> {
        let mut blocks = self.week().blocks;
        let Some(i) = blocks.iter().position(|b| b.id == id) else {
            return Err(oshi_core::Error::not_found(format!("no block `{id}`")));
        };
        block.id = id.to_string();
        blocks[i] = block;
        self.save_week(blocks).await
    }

    /// Removes one block. One-day changes made from it stay as blocks of
    /// their own.
    pub async fn remove_week_block(&self, id: &str) -> Result<WeekSaved> {
        let mut blocks = self.week().blocks;
        let before = blocks.len();
        blocks.retain(|b| b.id != id);
        if blocks.len() == before {
            return Err(oshi_core::Error::not_found(format!("no block `{id}`")));
        }
        for b in &mut blocks {
            if b.of.as_deref() == Some(id) {
                b.of = None;
            }
        }
        self.save_week(blocks).await
    }

    /// Commutes of blocks set to come from their place: the trip between
    /// her home and the place, worked out once here so the plan never
    /// waits for the network. Blocks whose place did not change keep what
    /// they had.
    async fn week_commutes(&self, blocks: &mut [WeekBlock]) -> Vec<String> {
        let mut notes = Vec::new();
        let saved = self.config().character.week.unwrap_or_default();
        let home = self.role_place(PlaceRole::Home);
        let scenes = self.scenes();
        for b in blocks.iter_mut() {
            if let Some(s) = &b.scene
                && !scenes.iter().any(|x| &x.id == s)
            {
                notes.push(format!("{}: there is no scene `{s}`.", b.title));
            }
            let place = match &b.place {
                Some(p) => match self.place(p) {
                    Some(place) => Some(place),
                    None => {
                        notes.push(format!("{}: there is no place `{p}`.", b.title));
                        None
                    }
                },
                None => None,
            };
            if !b.commute_from_place {
                continue;
            }
            let same = saved.iter().any(|o| {
                o.id == b.id
                    && o.place == b.place
                    && o.commute_from_place
                    && o.commute_before == b.commute_before
                    && o.commute_after == b.commute_after
                    && (o.commute_before > 0 || o.commute_after > 0)
            });
            if same {
                continue;
            }
            let (Some(place), Some(home)) = (place, home.as_ref()) else {
                if b.place.is_some() && home.is_none() {
                    notes.push(format!(
                        "{}: her home is not set, so the commute stays as it was.",
                        b.title
                    ));
                } else if b.place.is_none() {
                    notes.push(format!(
                        "{}: no place is set, so the commute stays as it was.",
                        b.title
                    ));
                }
                continue;
            };
            if place.id == home.id {
                b.commute_before = 0;
                b.commute_after = 0;
                continue;
            }
            let at = self.next_start(b);
            let there = self.leg(home, &place, at, &place.name).await;
            let back = self
                .leg(
                    &place,
                    home,
                    at + Duration::minutes(b.minutes() as i64),
                    "home",
                )
                .await;
            match (there, back) {
                (Some(t), back) => {
                    b.commute_before = t.minutes.min(week::MAX_COMMUTE);
                    b.commute_after = back.map_or(t.minutes, |l| l.minutes).min(week::MAX_COMMUTE);
                }
                (None, _) => notes.push(format!(
                    "{}: {} cannot be reached from home, so the commute stays as it was.",
                    b.title, place.name
                )),
            }
        }
        notes
    }

    /// When a block next starts, for looking up its commute at the hour
    /// it is used.
    fn next_start(&self, b: &WeekBlock) -> DateTime<Utc> {
        let tz = self.config().character.tz();
        let today = self.today();
        let date = (0..28)
            .map(|d| today + Duration::days(d))
            .find(|d| b.falls_on(*d))
            .unwrap_or(today);
        oshi_core::time::local_at(tz, date, b.start.hour as u32, b.start.minute as u32)
            .unwrap_or_else(|| self.now())
    }

    /// The prompt of the block of her week she is in at `t`, ready for
    /// "Right now". Not on the way there or back, nor during an activity.
    pub(crate) fn block_prompt(&self, life: &LifeSim, t: DateTime<Utc>) -> Option<String> {
        let b = life.block_at(t);
        if b.planned.is_some() {
            return None;
        }
        let f = b.fixed.as_ref().filter(|f| !f.travel)?;
        let text = prompt_safe(&life.week_block(&f.id)?.prompt);
        (!text.is_empty()).then_some(text)
    }

    /// `days` plans from `from`, with her activities, the source of each
    /// stretch and what became of each block. `draft` previews a week
    /// that is not saved; it is checked like a save.
    pub fn week_preview(
        &self,
        draft: Option<Vec<WeekBlock>>,
        from: Option<NaiveDate>,
        days: u32,
    ) -> Result<WeekPreview> {
        let cfg = self.config();
        let today = self.today();
        if from.is_some_and(|d| (d - today).num_days().abs() > MAX_PREVIEW_YEARS * 366) {
            return Err(oshi_core::Error::invalid(format!(
                "the preview starts at most {MAX_PREVIEW_YEARS} years from today"
            )));
        }
        let mut profile = cfg.character.clone();
        if let Some(mut blocks) = draft {
            tidy(&mut blocks);
            week::validate(&blocks)?;
            profile.week = Some(blocks);
        }
        let custom = profile.week.is_some();
        let blocks = profile.effective_week(today);
        let sim =
            LifeSim::new(profile.clone(), cfg.life.clone()).with_activities(self.activity_list());
        // Without a saved week the plan comes from the occupation; the
        // report reads its blocks as if they were saved.
        let report = if custom {
            sim.clone()
        } else {
            let mut p = profile;
            p.week = Some(blocks.clone());
            LifeSim::new(p, cfg.life.clone())
        };
        let from = from.unwrap_or(today);
        let days = days.clamp(1, MAX_PREVIEW_DAYS);
        let out = (0..days)
            .map(|i| {
                let date = from + Duration::days(i as i64);
                let plan = sim.day_plan(date);
                PreviewDay {
                    date,
                    blocks: plan
                        .blocks
                        .into_iter()
                        .map(|b| SourcedBlock {
                            source: source_of(&b),
                            block: b,
                        })
                        .collect(),
                    week: report.week_on(date),
                }
            })
            .collect();
        Ok(WeekPreview {
            from,
            today,
            timezone: cfg.character.tz().name().to_string(),
            blocks,
            custom,
            days: out,
        })
    }
}
