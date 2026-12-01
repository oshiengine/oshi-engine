//! Her week: blocks the owner sets (a job, classes, the gym, sleep), each
//! with the days it repeats on, its times, the commute around it, how
//! reachable she is and a prompt she reads while she is in it. The life
//! simulation places these first and generates the rest of the day around
//! them.

use chrono::{Datelike, Duration, NaiveDate, Weekday};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::activity::Activity;
use crate::character::{ClockTime, Occupation, OccupationKind};
use crate::text::is_slug;

pub const MAX_BLOCKS: usize = 60;
pub const MAX_TITLE: usize = 80;
pub const MAX_PROMPT: usize = 1000;
pub const MAX_COMMUTE: u32 = 240;
pub const MAX_JITTER: u32 = 60;
pub const MAX_EVERY_WEEKS: u32 = 12;
pub const MAX_SKIP_DATES: usize = 200;

/// Weeks of an "every N weeks" rule without `week_of` count from here.
const EPOCH_MONDAY: (i32, u32, u32) = (2024, 1, 1);

/// How the time inside a block is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// One stretch from start to end, with a break in the middle when it
    /// lasts five hours or more and `break_label` is set.
    #[default]
    Fixed,
    /// Classes until about one, lunch at the canteen, then classes, the
    /// library or study at home until the end.
    Classes,
    /// Two to four stretches, four to seven hours in all, between start
    /// and end, the first about 90 minutes after she wakes up.
    Flexible,
}

/// How long her availability windows last inside a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowLength {
    Short,
    #[default]
    Normal,
    Long,
}

impl WindowLength {
    /// What the window length worked out in `oshi-life` is multiplied by.
    pub fn factor(self) -> f64 {
        match self {
            WindowLength::Short => 0.4,
            WindowLength::Normal => 1.0,
            WindowLength::Long => 2.0,
        }
    }

    pub fn is_normal(&self) -> bool {
        *self == WindowLength::Normal
    }
}

/// One block of her week.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WeekBlock {
    /// Unique in the week: lowercase letters, digits and `-`.
    pub id: String,
    /// What her plan says while she is in it, e.g. "at the office".
    pub title: String,
    pub kind: Activity,
    pub shape: Shape,
    /// Weekdays it starts on.
    pub days: Vec<Weekday>,
    /// 1 every week, 2 every other week, and so on.
    pub every_weeks: u32,
    /// A date in a week it runs, for `every_weeks` over 1.
    pub week_of: Option<NaiveDate>,
    /// 0 every matching weekday; 1 to 5 only that one of the month (the
    /// first Monday); -1 the last one of the month.
    pub nth: i8,
    /// First and last date it runs, both included.
    pub from: Option<NaiveDate>,
    pub until: Option<NaiveDate>,
    /// One day only; `days` and the rules above are then not used.
    pub date: Option<NaiveDate>,
    /// Days it does not happen, for one-off changes.
    pub skip_dates: Vec<NaiveDate>,
    pub start: ClockTime,
    /// At or before `start`: it ends the next day.
    pub end: ClockTime,
    /// Minutes on the way there and back.
    pub commute_before: u32,
    pub commute_after: u32,
    /// Where it happens, a place id from `travel.md`.
    pub place: Option<String>,
    /// The commute is worked out from the trip between her home and
    /// `place` when the week is saved.
    pub commute_from_place: bool,
    /// How often she checks her phone, `0.0..=1.0`. It is her
    /// availability while she is in the block. f64 so a saved value
    /// reads 0.3 in `oshi.toml`, not 0.30000001192092896.
    pub phone: f64,
    pub window: WindowLength,
    /// Label of the break in the middle of a long block, e.g. "lunch
    /// break". Empty: no break.
    pub break_label: String,
    /// What she reads in "Right now" while she is in it.
    pub prompt: String,
    /// Novel mode scene she is in, instead of a scene matched by activity.
    pub scene: Option<String>,
    /// Start and end move by up to this many minutes from day to day.
    pub jitter_minutes: u32,
    /// Chance that she skips it on a day, `0.0..=1.0`.
    pub skip_chance: f64,
    /// It happens on the fixed holidays too (24 to 26 Dec, 31 Dec, 1 Jan).
    pub on_holidays: bool,
    pub enabled: bool,
    /// For a one-day change: the block it was made from.
    pub of: Option<String>,
}

impl Default for WeekBlock {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            kind: Activity::Work,
            shape: Shape::Fixed,
            days: vec![
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri,
            ],
            every_weeks: 1,
            week_of: None,
            nth: 0,
            from: None,
            until: None,
            date: None,
            skip_dates: Vec::new(),
            start: ClockTime::new(9, 0),
            end: ClockTime::new(17, 0),
            commute_before: 0,
            commute_after: 0,
            place: None,
            commute_from_place: false,
            phone: 0.3,
            window: WindowLength::Normal,
            break_label: String::new(),
            prompt: String::new(),
            scene: None,
            jitter_minutes: 0,
            skip_chance: 0.0,
            on_holidays: false,
            enabled: true,
            of: None,
        }
    }
}

fn monday(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

fn days_in_month(d: NaiveDate) -> u32 {
    let (y, m) = if d.month() == 12 {
        (d.year() + 1, 1)
    } else {
        (d.year(), d.month() + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1)
        .and_then(|n| n.pred_opt())
        .map_or(28, |l| l.day())
}

impl WeekBlock {
    /// Whether it starts on `date`, holidays and the skip roll aside.
    pub fn falls_on(&self, date: NaiveDate) -> bool {
        if !self.enabled || self.skip_dates.contains(&date) {
            return false;
        }
        if let Some(d) = self.date {
            return d == date;
        }
        if self.from.is_some_and(|f| date < f) || self.until.is_some_and(|u| date > u) {
            return false;
        }
        if !self.days.contains(&date.weekday()) {
            return false;
        }
        if self.every_weeks > 1 {
            let epoch = NaiveDate::from_ymd_opt(EPOCH_MONDAY.0, EPOCH_MONDAY.1, EPOCH_MONDAY.2)
                .unwrap_or_default();
            let anchor = monday(self.week_of.unwrap_or(epoch));
            let weeks = (monday(date) - anchor).num_days().div_euclid(7);
            if weeks.rem_euclid(self.every_weeks as i64) != 0 {
                return false;
            }
        }
        match self.nth {
            0 => true,
            n if n > 0 => (date.day() - 1) / 7 + 1 == n as u32,
            _ => date.day() + 7 > days_in_month(date),
        }
    }

    /// Where two blocks overlap the higher one wins: a single day (3),
    /// then a date range (2), then the rest (1). Between equals the later
    /// one in the list wins.
    pub fn priority(&self) -> u8 {
        if self.date.is_some() {
            3
        } else if self.from.is_some() || self.until.is_some() {
            2
        } else {
            1
        }
    }

    /// It ends the day after it starts.
    pub fn crosses_midnight(&self) -> bool {
        self.end <= self.start
    }

    /// Scheduled length in minutes, without the commute.
    pub fn minutes(&self) -> u32 {
        let (s, e) = (self.start.minutes(), self.end.minutes());
        if e > s { e - s } else { e + 1440 - s }
    }

    /// A night of sleep, which takes the place of generated sleep: a sleep
    /// block that crosses midnight or starts before noon.
    pub fn is_night(&self) -> bool {
        self.kind == Activity::Sleep && (self.crosses_midnight() || self.start.hour < 12)
    }

    /// Phone availability limited to `0.0..=1.0`.
    pub fn phone(&self) -> f32 {
        let p = self.phone as f32;
        if p.is_finite() {
            p.clamp(0.0, 1.0)
        } else {
            0.3
        }
    }

    pub fn skip_chance(&self) -> f64 {
        if self.skip_chance.is_finite() {
            self.skip_chance.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    fn check(&self, at: &str) -> Result<(), Error> {
        let bad = |what: String| Err(Error::invalid(format!("{at}: {what}")));
        if !is_slug(&self.id) {
            return bad(format!(
                "id `{}` must be lowercase letters, digits and -, at most 40",
                self.id
            ));
        }
        let title = self.title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE || title.contains('\n') {
            return bad(format!(
                "title must be one line of 1 to {MAX_TITLE} characters"
            ));
        }
        if self.date.is_none() && self.days.is_empty() {
            return bad("needs at least one day, or a date".into());
        }
        if !(1..=MAX_EVERY_WEEKS).contains(&self.every_weeks) {
            return bad(format!("every_weeks must be 1 to {MAX_EVERY_WEEKS}"));
        }
        if !(-1..=5).contains(&self.nth) {
            return bad("nth must be -1 (the last) or 0 to 5".into());
        }
        if let (Some(f), Some(u)) = (self.from, self.until)
            && u < f
        {
            return bad("until comes before from".into());
        }
        if self.start == self.end {
            return bad("start and end are the same".into());
        }
        if self.commute_before > MAX_COMMUTE || self.commute_after > MAX_COMMUTE {
            return bad(format!("a commute is at most {MAX_COMMUTE} minutes"));
        }
        if !(0.0..=1.0).contains(&self.phone) {
            return bad("phone must be 0 to 1".into());
        }
        if !(0.0..=1.0).contains(&self.skip_chance) {
            return bad("skip_chance must be 0 to 1".into());
        }
        if self.jitter_minutes > MAX_JITTER {
            return bad(format!("jitter_minutes is at most {MAX_JITTER}"));
        }
        if self.prompt.chars().count() > MAX_PROMPT {
            return bad(format!("the prompt is longer than {MAX_PROMPT} characters"));
        }
        if self.break_label.chars().count() > MAX_TITLE || self.break_label.contains('\n') {
            return bad(format!(
                "break_label must be one line of at most {MAX_TITLE} characters"
            ));
        }
        if self.skip_dates.len() > MAX_SKIP_DATES {
            return bad(format!("at most {MAX_SKIP_DATES} skip_dates"));
        }
        for (name, v) in [
            ("scene", &self.scene),
            ("place", &self.place),
            ("of", &self.of),
        ] {
            if let Some(v) = v
                && !is_slug(v)
            {
                return bad(format!("{name} `{v}` is not an id"));
            }
        }
        Ok(())
    }
}

/// Checks a whole week: each block, unique ids, and the size.
pub fn validate(blocks: &[WeekBlock]) -> Result<(), Error> {
    if blocks.len() > MAX_BLOCKS {
        return Err(Error::invalid(format!(
            "character.week has more than {MAX_BLOCKS} blocks"
        )));
    }
    for (i, b) in blocks.iter().enumerate() {
        b.check(&format!("character.week[{i}]"))?;
        if blocks[..i].iter().any(|o| o.id == b.id) {
            return Err(Error::invalid(format!(
                "character.week[{i}]: id `{}` is used twice",
                b.id
            )));
        }
    }
    Ok(())
}

/// An id for a new block: `wanted` made into a slug, with `-2`, `-3` ...
/// when it is taken.
pub fn free_id(blocks: &[WeekBlock], wanted: &str) -> String {
    let base = crate::text::slugify(wanted)
        .map(|s| s.chars().take(34).collect::<String>())
        .map(|s| s.trim_end_matches('-').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "block".into());
    if !blocks.iter().any(|b| b.id == base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| !blocks.iter().any(|b| &b.id == id))
        .unwrap_or(base)
}

/// The occupation's f32 as the f64 a block keeps: the shortest decimal
/// that reads back as the same f32, so 0.3 stays 0.3.
fn unit(v: f32, default: f64) -> f64 {
    if !v.is_finite() {
        return default;
    }
    let v = v.clamp(0.0, 1.0);
    format!("{v}").parse().unwrap_or(v as f64)
}

/// The blocks the occupation settings stand for, so a profile without a
/// week keeps the same days. `today` places the rotation of shift work.
///
/// The ids are what the plan's random draws are seeded with: `work` gives
/// the same draws the occupation used.
pub fn from_occupation(occ: &Occupation, seed: u64, today: NaiveDate) -> Vec<WeekBlock> {
    let commute = occ.commute_minutes.min(MAX_COMMUTE);
    let base = WeekBlock {
        id: "work".into(),
        kind: Activity::Work,
        days: occ.work_days.clone(),
        start: occ.start,
        end: occ.end,
        commute_before: commute,
        commute_after: commute,
        phone: unit(occ.phone_at_work, 0.3),
        skip_chance: 0.03,
        prompt: String::new(),
        ..WeekBlock::default()
    };
    match occ.kind {
        OccupationKind::Office => vec![WeekBlock {
            title: "at the office".into(),
            break_label: "lunch break".into(),
            ..base
        }],
        OccupationKind::Remote => vec![WeekBlock {
            title: "working from home".into(),
            break_label: "lunch at home".into(),
            commute_before: 0,
            commute_after: 0,
            phone: base.phone.max(0.45),
            ..base
        }],
        OccupationKind::Student => vec![WeekBlock {
            title: "in class".into(),
            kind: Activity::Study,
            shape: Shape::Classes,
            phone: Activity::Study.base_availability() as f64,
            ..base
        }],
        OccupationKind::Freelance | OccupationKind::Creative => vec![WeekBlock {
            title: if occ.kind == OccupationKind::Freelance {
                "doing freelance work"
            } else {
                "working on a creative project"
            }
            .into(),
            shape: Shape::Flexible,
            start: ClockTime::new(8, 0),
            end: ClockTime::new(22, 0),
            commute_before: 0,
            commute_after: 0,
            ..base
        }],
        OccupationKind::Shift => shift_blocks(&base, seed, today),
        OccupationKind::Unemployed => Vec::new(),
    }
}

/// Morning, afternoon and night shifts, each every third week, in the
/// order the occupation rotated them in `today`'s year.
fn shift_blocks(base: &WeekBlock, seed: u64, today: NaiveDate) -> Vec<WeekBlock> {
    let week = today.iso_week().week() as u64;
    let now_slot = (week + seed % 3) % 3;
    let shifts = [
        ("work-morning", "on the morning shift", (6, 0), (14, 0)),
        ("work-afternoon", "on the afternoon shift", (14, 0), (22, 0)),
        ("work-night", "on the night shift", (22, 0), (6, 0)),
    ];
    shifts
        .iter()
        .enumerate()
        .map(|(slot, (id, title, s, e))| {
            let ahead = (slot as u64 + 3 - now_slot) % 3;
            WeekBlock {
                id: (*id).into(),
                title: (*title).into(),
                start: ClockTime::new(s.0, s.1),
                end: ClockTime::new(e.0, e.1),
                every_weeks: 3,
                week_of: Some(monday(today) + Duration::weeks(ahead as i64)),
                break_label: "a break".into(),
                ..base.clone()
            }
        })
        .collect()
}

/// A starting point for new blocks. Names are in `locales/en/engine.ftl`
/// as `engine-preset-<id>`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub blocks: Vec<WeekBlock>,
}

pub const PRESET_IDS: [&str; 10] = [
    "full_time_job",
    "part_time_job",
    "side_hustle",
    "school",
    "shift_work",
    "gym",
    "classes",
    "family_time",
    "free_time",
    "sleep",
];

const WEEKDAYS: [Weekday; 5] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
];

/// Every preset. `today` anchors the rotation of shift work.
pub fn presets(today: NaiveDate) -> Vec<Preset> {
    PRESET_IDS
        .iter()
        .filter_map(|id| preset(id, today))
        .collect()
}

/// One preset; every field is filled in.
pub fn preset(id: &str, today: NaiveDate) -> Option<Preset> {
    let t = |h: u8, m: u8| ClockTime::new(h, m);
    let b = |id: &str, title: &str, kind: Activity| WeekBlock {
        id: id.into(),
        title: title.into(),
        kind,
        ..WeekBlock::default()
    };
    let blocks = match id {
        "full_time_job" => vec![WeekBlock {
            days: WEEKDAYS.to_vec(),
            start: t(9, 0),
            end: t(17, 30),
            commute_before: 30,
            commute_after: 30,
            phone: 0.3,
            break_label: "lunch break".into(),
            prompt: "You are at work. You can look at your phone between tasks; keep answers short and say when you are busy.".into(),
            jitter_minutes: 5,
            skip_chance: 0.03,
            ..b("job", "at the office", Activity::Work)
        }],
        "part_time_job" => vec![WeekBlock {
            days: WEEKDAYS.to_vec(),
            start: t(9, 0),
            end: t(13, 0),
            commute_before: 20,
            commute_after: 20,
            phone: 0.35,
            prompt: "You are at your part-time job. Answer only in a quiet moment, in a few words.".into(),
            jitter_minutes: 5,
            skip_chance: 0.03,
            ..b("part-time-job", "at work", Activity::Work)
        }],
        "side_hustle" => vec![WeekBlock {
            days: vec![Weekday::Tue, Weekday::Thu],
            start: t(18, 30),
            end: t(21, 30),
            phone: 0.5,
            window: WindowLength::Short,
            prompt: "You are working on your side hustle at home. You check the phone now and then but want to get things done.".into(),
            jitter_minutes: 10,
            skip_chance: 0.1,
            ..b("side-hustle", "working on the side hustle", Activity::Work)
        }],
        "school" => vec![WeekBlock {
            shape: Shape::Classes,
            days: WEEKDAYS.to_vec(),
            start: t(9, 0),
            end: t(16, 0),
            commute_before: 30,
            commute_after: 30,
            phone: 0.3,
            prompt: "You are at university. During lectures you can only glance at your phone.".into(),
            jitter_minutes: 5,
            skip_chance: 0.04,
            ..b("school", "in class", Activity::Study)
        }],
        "shift_work" => {
            let mut v = shift_blocks(
                &WeekBlock {
                    days: WEEKDAYS.to_vec(),
                    commute_before: 25,
                    commute_after: 25,
                    phone: 0.25,
                    prompt: "You are on shift. There is little time for the phone until your break.".into(),
                    jitter_minutes: 0,
                    skip_chance: 0.03,
                    on_holidays: true,
                    ..b("shift", "on shift", Activity::Work)
                },
                0,
                today,
            );
            for (blk, id) in v.iter_mut().zip(["shift-morning", "shift-afternoon", "shift-night"]) {
                blk.id = id.into();
            }
            v
        }
        "gym" => vec![WeekBlock {
            days: vec![Weekday::Mon, Weekday::Wed, Weekday::Fri],
            start: t(18, 30),
            end: t(19, 45),
            commute_before: 15,
            commute_after: 15,
            phone: 0.1,
            window: WindowLength::Short,
            prompt: "You are at the gym, working out. You only see messages between sets.".into(),
            jitter_minutes: 15,
            skip_chance: 0.15,
            ..b("gym", "at the gym", Activity::Exercise)
        }],
        "classes" => vec![WeekBlock {
            days: vec![Weekday::Tue, Weekday::Thu],
            start: t(19, 0),
            end: t(20, 30),
            commute_before: 20,
            commute_after: 20,
            phone: 0.15,
            window: WindowLength::Short,
            prompt: "You are at your evening class. You can only read messages in the short pause.".into(),
            jitter_minutes: 0,
            skip_chance: 0.05,
            ..b("classes", "at a language class", Activity::Study)
        }],
        "family_time" => vec![WeekBlock {
            days: vec![Weekday::Sun],
            start: t(12, 30),
            end: t(16, 0),
            commute_before: 30,
            commute_after: 30,
            phone: 0.3,
            prompt: "You are with your family. You do not want to be on the phone at the table.".into(),
            jitter_minutes: 15,
            skip_chance: 0.1,
            on_holidays: true,
            ..b("family", "with family", Activity::Social)
        }],
        "free_time" => vec![WeekBlock {
            days: WEEKDAYS.to_vec(),
            start: t(20, 30),
            end: t(22, 30),
            phone: 0.9,
            window: WindowLength::Long,
            prompt: "You have the evening to yourself and are happy to chat.".into(),
            jitter_minutes: 15,
            on_holidays: true,
            ..b("free-time", "relaxing at home", Activity::Free)
        }],
        "sleep" => vec![WeekBlock {
            days: vec![
                Weekday::Sun,
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
            ],
            start: t(23, 30),
            end: t(7, 0),
            phone: 0.0,
            window: WindowLength::Short,
            jitter_minutes: 15,
            on_holidays: true,
            ..b("sleep", "sleeping", Activity::Sleep)
        }],
        _ => return None,
    };
    let id = PRESET_IDS.iter().find(|p| **p == id)?;
    Some(Preset { id, blocks })
}
