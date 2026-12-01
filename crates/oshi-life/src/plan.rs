//! Day plan generation. See the crate docs for the algorithm.
//!
//! Everything here works in local wall-clock minutes after midnight of the
//! planned date. Values past 1440 belong to the next day; that is how sleep
//! and night shifts cross midnight. Conversion to UTC happens once, at the
//! end, in [`Planner::day_plan`].

use chrono::{Datelike, NaiveDate, Weekday};
use chrono_tz::Tz;
use oshi_core::character::{CharacterProfile, Chronotype, OccupationKind};
use oshi_core::rng::SplitMix64;
use oshi_core::week::{MAX_COMMUTE, MAX_JITTER, Shape, WeekBlock, WindowLength};

use crate::activity::{Activity, Block, DayPlan, FixedRef};
use crate::season::{Season, season};
use crate::tz::{day_bounds, local_minutes, next_day, prev_day};

pub(crate) const DAY: i32 = 1440;

const fn hm(h: i32, m: i32) -> i32 {
    h * 60 + m
}

/// `v` limited to `lo..=hi` without panicking when `lo > hi` (then `hi` wins).
fn clampi(v: i32, lo: i32, hi: i32) -> i32 {
    v.max(lo).min(hi)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Seg {
    pub start: i32,
    pub end: i32,
    pub activity: Activity,
    pub label: String,
    /// Availability a block of her week sets; `None` takes the activity's.
    pub avail: Option<f32>,
    pub fixed: Option<FixedRef>,
}

impl Seg {
    /// The same stretch with other times.
    fn at(&self, start: i32, end: i32) -> Seg {
        Seg {
            start,
            end,
            ..self.clone()
        }
    }

    fn same_as(&self, o: &Seg) -> bool {
        self.activity == o.activity
            && self.label == o.label
            && self.avail == o.avail
            && self.fixed == o.fixed
    }
}

fn seg(start: i32, end: i32, activity: Activity, label: &str) -> Seg {
    Seg {
        start,
        end,
        activity,
        label: label.to_string(),
        avail: None,
        fixed: None,
    }
}

/// Marks the stretches of one block of her week: its activity gets the
/// block's availability, the commute is the way there or back.
fn tag(segs: &mut [Seg], b: &WeekBlock) {
    for s in segs {
        let travel = s.activity == Activity::Commute;
        s.fixed = Some(FixedRef::of(b, travel));
        s.avail = (s.activity == b.kind).then(|| b.phone());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holiday {
    ChristmasEve,
    Christmas,
    StStephen,
    NewYearsEve,
    NewYear,
}

fn holiday(date: NaiveDate) -> Option<Holiday> {
    match (date.month(), date.day()) {
        (12, 24) => Some(Holiday::ChristmasEve),
        (12, 25) => Some(Holiday::Christmas),
        (12, 26) => Some(Holiday::StStephen),
        (12, 31) => Some(Holiday::NewYearsEve),
        (1, 1) => Some(Holiday::NewYear),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FreeKind {
    /// Not one of her work days.
    Rest,
    Holiday(Holiday),
    /// Random day off on a work day.
    DayOff,
    /// No occupation with fixed work.
    NoWork,
}

/// What she has to do on a day: work, or the blocks of her week.
#[derive(Debug, Clone)]
pub(crate) struct WorkDay {
    /// Commute, work and breaks, sorted and non-overlapping.
    pub segs: Vec<Seg>,
    /// When the first obligation starts (leaving home, or sitting down to work).
    pub leave_at: i32,
    /// When the last obligation ends, including the commute home.
    pub end: i32,
    /// A meal break already falls in the evening.
    pub had_dinner: bool,
    /// From leaving to getting back, one per block; free time inside is a break.
    pub spans: Vec<(i32, i32)>,
    /// Where her evening starts: the end of the blocks that start before
    /// 17:00 (of all blocks when none does), when that is before midnight.
    pub evening_from: Option<i32>,
}

impl WorkDay {
    fn new(segs: Vec<Seg>, spans: Vec<(i32, i32)>) -> Option<Self> {
        let leave_at = segs.first()?.start;
        let end = segs.iter().map(|s| s.end).max()?;
        let had_dinner = segs
            .iter()
            .any(|s| s.activity == Activity::Meal && (hm(17, 0)..=hm(21, 30)).contains(&s.start));
        // The blocks of the day proper; with none of those, all of them.
        let early = spans
            .iter()
            .filter(|(s, _)| *s < hm(17, 0))
            .map(|(_, e)| *e)
            .max();
        let evening = early.or_else(|| spans.iter().map(|(_, e)| *e).max());
        Some(Self {
            segs,
            leave_at,
            end,
            had_dinner,
            spans,
            evening_from: evening.filter(|e| *e <= DAY),
        })
    }

    /// A block of her week covers this kind of activity today.
    fn covers(&self, a: Activity) -> bool {
        self.segs
            .iter()
            .any(|s| s.activity == a && s.fixed.as_ref().is_some_and(|f| !f.travel))
    }
}

#[derive(Debug, Clone)]
pub(crate) enum DayKind {
    Work(WorkDay),
    /// A free day; with a week, the blocks she still has (the gym, a class).
    Free(FreeKind, Option<WorkDay>),
}

impl DayKind {
    /// Everything fixed on the day, work or not.
    fn obligations(&self) -> Option<&WorkDay> {
        match self {
            DayKind::Work(w) => Some(w),
            DayKind::Free(_, w) => w.as_ref(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Night {
    /// Wake time on the planned date.
    pub wake: i32,
    pub routine: i32,
    /// Length of the sleep that ends at `wake`.
    pub duration: i32,
    /// A sleep block of her week, when it set this night.
    pub sleep: Option<Seg>,
}

/// One awake stretch: `segs` cover `[wake, bed)` without gaps.
#[derive(Debug, Clone)]
pub(crate) struct Raw {
    pub wake: i32,
    pub bed: i32,
    pub segs: Vec<Seg>,
    /// Sleep block behind the night that ends at `wake`.
    pub sleep_before: Option<Seg>,
    /// Sleep block behind the night that starts at `bed`.
    pub sleep_after: Option<Seg>,
}

/// A sleep block's night, in minutes of the date it ends on.
struct SleepNight {
    bed: i32,
    wake: i32,
    seg: Seg,
}

/// One block of her week on one date, before overlaps are settled.
#[derive(Debug, Clone)]
pub(crate) struct Placed<'a> {
    pub index: usize,
    pub block: &'a WeekBlock,
    /// Local minutes of the date, after the jitter, commute included.
    pub start: i32,
    pub end: i32,
    pub segs: Vec<Seg>,
}

/// What became of one block of her week on one date.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BlockDay {
    pub index: usize,
    /// Local minutes of the date the block starts on, commute included.
    /// Nights are in minutes of the date they start on, too.
    pub start: i32,
    pub end: i32,
    pub skipped: bool,
    pub holiday: bool,
    /// Blocks that took some of its time.
    pub lost_to: Vec<usize>,
}

/// Sorted, non-overlapping segments inside `[lo, hi)`.
struct Timeline {
    lo: i32,
    hi: i32,
    segs: Vec<Seg>,
}

impl Timeline {
    fn new(lo: i32, hi: i32) -> Self {
        Self {
            lo,
            hi: hi.max(lo),
            segs: Vec::new(),
        }
    }

    fn gaps(&self, lo: i32, hi: i32) -> Vec<(i32, i32)> {
        let lo = lo.max(self.lo);
        let hi = hi.min(self.hi);
        let mut out = Vec::new();
        let mut cur = lo;
        for s in &self.segs {
            if s.end <= cur {
                continue;
            }
            if s.start >= hi {
                break;
            }
            if s.start > cur {
                out.push((cur, s.start));
            }
            cur = cur.max(s.end);
        }
        if cur < hi {
            out.push((cur, hi));
        }
        out
    }

    fn insert(&mut self, s: Seg) {
        let pos = self
            .segs
            .iter()
            .position(|x| x.start >= s.end)
            .unwrap_or(self.segs.len());
        self.segs.insert(pos, s);
    }

    /// Adds `s` wherever its time is still free.
    fn fill(&mut self, s: &Seg) {
        for (a, b) in self.gaps(s.start, s.end) {
            self.insert(s.at(a, b));
        }
    }

    /// First fit inside `[lo, hi)` starting no earlier than `earliest` and no
    /// later than `latest_start`. The item may be shortened to `min_len`.
    #[allow(clippy::too_many_arguments)]
    fn place(
        &mut self,
        lo: i32,
        hi: i32,
        earliest: i32,
        latest_start: i32,
        len: i32,
        min_len: i32,
        activity: Activity,
        label: &str,
    ) -> Option<(i32, i32)> {
        for (gs, ge) in self.gaps(lo, hi) {
            let s = gs.max(earliest);
            if s > latest_start {
                return None;
            }
            let e = (s + len).min(ge);
            if e - s >= min_len.max(1) {
                self.insert(seg(s, e, activity, label));
                return Some((s, e));
            }
        }
        None
    }

    fn has(&self, f: impl Fn(&Seg) -> bool) -> bool {
        self.segs.iter().any(f)
    }

    /// Fills the remaining gaps with free time.
    fn finish(mut self, mut label: impl FnMut(i32, i32) -> String) -> Vec<Seg> {
        for (s, e) in self.gaps(self.lo, self.hi) {
            let l = label(s, e);
            self.insert(seg(s, e, Activity::Free, &l));
        }
        self.segs
    }
}

pub(crate) struct Planner<'a> {
    pub profile: &'a CharacterProfile,
    pub tz: Tz,
}

impl<'a> Planner<'a> {
    pub fn new(profile: &'a CharacterProfile) -> Self {
        Self {
            profile,
            tz: profile.tz(),
        }
    }

    fn rng(&self, tag: &str, date: NaiveDate) -> SplitMix64 {
        let d = date.to_string();
        SplitMix64::from_parts(&[
            &self.profile.seed.to_le_bytes(),
            tag.as_bytes(),
            d.as_bytes(),
        ])
    }

    fn season(&self, date: NaiveDate) -> Season {
        season(date, self.tz.name())
    }

    fn sociability(&self) -> f64 {
        unit(self.profile.sociability as f64, 0.5)
    }

    fn base_wake(&self) -> i32 {
        match self.profile.chronotype {
            Chronotype::Early => hm(6, 30),
            Chronotype::Intermediate => hm(7, 30),
            Chronotype::Night => hm(9, 30),
        }
    }

    pub fn availability(&self, activity: Activity) -> f32 {
        let occ = &self.profile.occupation;
        let phone = unit(occ.phone_at_work as f64, 0.3) as f32;
        match activity {
            Activity::Work if occ.kind == OccupationKind::Remote => phone.max(0.45),
            Activity::Work => phone,
            a => a.base_availability(),
        }
    }

    /// Her week, when the owner set one.
    fn week(&self) -> Option<&'a [WeekBlock]> {
        self.profile.week.as_deref()
    }

    pub fn day_kind(&self, date: NaiveDate) -> DayKind {
        if let Some(week) = self.week() {
            return self.week_day(week, date).0;
        }
        let occ = &self.profile.occupation;
        if let Some(h) = holiday(date) {
            return DayKind::Free(FreeKind::Holiday(h), None);
        }
        if occ.kind == OccupationKind::Unemployed {
            return DayKind::Free(FreeKind::NoWork, None);
        }
        if !occ.work_days.contains(&date.weekday()) {
            return DayKind::Free(FreeKind::Rest, None);
        }
        let mut rng = self.rng("work", date);
        if rng.chance(0.03) {
            return DayKind::Free(FreeKind::DayOff, None);
        }
        DayKind::Work(self.work_day(date, &mut rng))
    }

    /// A work day from the occupation settings. Its stretches carry the
    /// ids of the blocks `oshi_core::week::from_occupation` makes, so the
    /// plan reads the same once the owner saves those as her week.
    fn work_day(&self, date: NaiveDate, rng: &mut SplitMix64) -> WorkDay {
        let occ = &self.profile.occupation;
        let start = occ.start.minutes() as i32;
        let mut end = occ.end.minutes() as i32;
        if end <= start {
            end += DAY;
        }
        let commute = (occ.commute_minutes.min(240)) as i32;
        let (segs, id, title) = match occ.kind {
            OccupationKind::Office | OccupationKind::Unemployed => (
                fixed_job(
                    start,
                    end,
                    (commute, commute),
                    "at the office",
                    "lunch break",
                    Activity::Work,
                    rng,
                ),
                "work",
                "at the office",
            ),
            OccupationKind::Remote => (
                fixed_job(
                    start,
                    end,
                    (0, 0),
                    "working from home",
                    "lunch at home",
                    Activity::Work,
                    rng,
                ),
                "work",
                "working from home",
            ),
            OccupationKind::Student => (
                student(start, end, (commute, commute), "in class", rng),
                "work",
                "in class",
            ),
            OccupationKind::Shift => self.shift(date, commute, rng),
            OccupationKind::Freelance => (
                self.flexible(
                    "doing freelance work",
                    Activity::Work,
                    (hm(8, 0), hm(22, 0)),
                    rng,
                ),
                "work",
                "doing freelance work",
            ),
            OccupationKind::Creative => (
                self.flexible(
                    "working on a creative project",
                    Activity::Work,
                    (hm(8, 0), hm(22, 0)),
                    rng,
                ),
                "work",
                "working on a creative project",
            ),
        };
        let segs: Vec<Seg> = segs
            .into_iter()
            .map(|s| Seg {
                fixed: Some(FixedRef {
                    id: id.into(),
                    title: title.into(),
                    travel: s.activity == Activity::Commute,
                    scene: None,
                    place: None,
                    window: WindowLength::Normal,
                }),
                ..s
            })
            .collect();
        let span = (
            segs.first().map(|s| s.start).unwrap_or(start),
            segs.last().map(|s| s.end).unwrap_or(end),
        );
        WorkDay::new(segs, vec![span]).unwrap_or(WorkDay {
            segs: Vec::new(),
            leave_at: start,
            end,
            had_dinner: false,
            spans: vec![(start, end)],
            evening_from: (end <= DAY).then_some(end),
        })
    }

    /// Morning, afternoon and night shifts rotate by ISO week.
    fn shift(
        &self,
        date: NaiveDate,
        commute: i32,
        rng: &mut SplitMix64,
    ) -> (Vec<Seg>, &'static str, &'static str) {
        let week = date.iso_week().week() as u64;
        let (start, end, label, id) = match (week + self.profile.seed % 3) % 3 {
            0 => (hm(6, 0), hm(14, 0), "on the morning shift", "work-morning"),
            1 => (
                hm(14, 0),
                hm(22, 0),
                "on the afternoon shift",
                "work-afternoon",
            ),
            _ => (
                hm(22, 0),
                DAY + hm(6, 0),
                "on the night shift",
                "work-night",
            ),
        };
        (
            fixed_job(
                start,
                end,
                (commute, commute),
                label,
                "a break",
                Activity::Work,
                rng,
            ),
            id,
            label,
        )
    }

    /// Two to four blocks, four to seven hours in total, at home, starting
    /// about 90 minutes after her usual wake time and inside `lo..hi`.
    fn flexible(
        &self,
        label: &str,
        activity: Activity,
        (lo, hi): (i32, i32),
        rng: &mut SplitMix64,
    ) -> Vec<Seg> {
        let total = rng.range_i64(240, 420) as f64;
        let n = rng.range_i64(2, 4) as usize;
        let weights: Vec<f64> = (0..n).map(|_| rng.range_f64(0.6, 1.4)).collect();
        let sum: f64 = weights.iter().sum::<f64>().max(1e-6);
        let mut t = (self.base_wake() + 90 + rng.range_i64(0, 60) as i32).max(lo);
        let mut out = Vec::new();
        for w in weights {
            if t >= hi - 60 {
                break;
            }
            let len = ((total * w / sum).round() as i32).max(45);
            let e = (t + len).min(hi);
            out.push(seg(t, e, activity, label));
            t = e + rng.range_i64(30, 90) as i32;
        }
        out
    }

    // ---- her week ---------------------------------------------------------

    /// The stretches of one block on `date`, with its jitter, or `None`
    /// when the skip roll leaves it out. Draws come from a stream of the
    /// block's own, so changing one block leaves the others alone.
    fn place_block(&self, b: &WeekBlock, date: NaiveDate) -> Option<(i32, i32, Vec<Seg>)> {
        let mut rng = self.rng(&b.id, date);
        if rng.chance(b.skip_chance()) {
            return None;
        }
        let mut s = b.start.minutes() as i32;
        let mut e = b.end.minutes() as i32;
        if e <= s {
            e += DAY;
        }
        if b.jitter_minutes > 0 {
            let j = b.jitter_minutes.min(MAX_JITTER) as i64;
            s += rng.range_i64(-j, j) as i32;
            e += rng.range_i64(-j, j) as i32;
            e = e.max(s + 15);
        }
        let before = b.commute_before.min(MAX_COMMUTE) as i32;
        let after = b.commute_after.min(MAX_COMMUTE) as i32;
        let title = b.title.trim();
        let mut segs = match b.shape {
            Shape::Fixed => fixed_job(
                s,
                e,
                (before, after),
                title,
                b.break_label.trim(),
                b.kind,
                &mut rng,
            ),
            Shape::Classes => student(s, e, (before, after), title, &mut rng),
            Shape::Flexible => self.flexible(title, b.kind, (s, e), &mut rng),
        };
        tag(&mut segs, b);
        let from = segs.first().map_or(s, |x| x.start);
        let to = segs.iter().map(|x| x.end).max().unwrap_or(e);
        Some((from, to, segs))
    }

    /// The blocks of her week that start on `date` (nights aside), each
    /// placed with its jitter, and what became of every block that falls
    /// on it.
    fn placed(&self, week: &'a [WeekBlock], date: NaiveDate) -> (Vec<Placed<'a>>, Vec<BlockDay>) {
        let hol = holiday(date).is_some();
        let mut placed = Vec::new();
        let mut report = Vec::new();
        for (index, b) in week.iter().enumerate() {
            if b.is_night() || !b.falls_on(date) {
                continue;
            }
            let (s0, e0) = scheduled(b);
            if hol && !b.on_holidays {
                report.push(BlockDay {
                    index,
                    start: s0,
                    end: e0,
                    skipped: false,
                    holiday: true,
                    lost_to: Vec::new(),
                });
                continue;
            }
            match self.place_block(b, date) {
                Some((start, end, segs)) => {
                    report.push(BlockDay {
                        index,
                        start,
                        end,
                        skipped: false,
                        holiday: false,
                        lost_to: Vec::new(),
                    });
                    placed.push(Placed {
                        index,
                        block: b,
                        start,
                        end,
                        segs,
                    });
                }
                None => report.push(BlockDay {
                    index,
                    start: s0,
                    end: e0,
                    skipped: true,
                    holiday: false,
                    lost_to: Vec::new(),
                }),
            }
        }
        // Who wins where they overlap: the higher priority, then the later one.
        let rank = |p: &Placed| (p.block.priority(), p.index);
        for a in &placed {
            for b in &placed {
                if rank(b) > rank(a)
                    && b.start < a.end
                    && a.start < b.end
                    && let Some(r) = report.iter_mut().find(|r| r.index == a.index)
                {
                    r.lost_to.push(b.index);
                }
            }
        }
        (placed, report)
    }

    /// A day planned from her week: the kind of day, and what became of
    /// each block. A day is a work day when her work and study blocks add
    /// up to three hours or more.
    fn week_day(&self, week: &'a [WeekBlock], date: NaiveDate) -> (DayKind, Vec<BlockDay>) {
        let (mut placed, report) = self.placed(week, date);
        placed.sort_by_key(|p| std::cmp::Reverse((p.block.priority(), p.index)));
        let mut tl = Timeline::new(-DAY, 3 * DAY);
        let mut spans = Vec::new();
        for p in &placed {
            for s in &p.segs {
                tl.fill(s);
            }
            let mine = tl
                .segs
                .iter()
                .filter(|s| s.fixed.as_ref().is_some_and(|f| f.id == p.block.id));
            let (lo, hi) = mine.fold((i32::MAX, i32::MIN), |(lo, hi), s| {
                (lo.min(s.start), hi.max(s.end))
            });
            if lo < hi {
                spans.push((lo, hi));
            }
        }
        spans.sort();
        let is_work = |a: Activity| matches!(a, Activity::Work | Activity::Study);
        let work_minutes: u32 = placed
            .iter()
            .filter(|p| is_work(p.block.kind))
            .map(|p| p.block.minutes())
            .sum();
        let fixed = WorkDay::new(tl.segs, spans);
        let kind = match fixed {
            Some(w) if work_minutes >= 180 => DayKind::Work(w),
            fixed => {
                let skipped_work = report
                    .iter()
                    .any(|r| r.skipped && week.get(r.index).is_some_and(|b| is_work(b.kind)));
                let free = if let Some(h) = holiday(date) {
                    FreeKind::Holiday(h)
                } else if skipped_work {
                    FreeKind::DayOff
                } else if week.iter().any(|b| is_work(b.kind) && b.enabled) {
                    FreeKind::Rest
                } else {
                    FreeKind::NoWork
                };
                DayKind::Free(free, fixed)
            }
        };
        (kind, report)
    }

    /// The night that ends on `date`, when a sleep block of her week sets
    /// it: one that crosses midnight from the day before, or one that
    /// starts on `date` before noon. Minutes are of `date`.
    fn sleep_night(&self, date: NaiveDate) -> Option<SleepNight> {
        let week = self.week()?;
        let prev = prev_day(date);
        let mut best: Option<((u8, usize), SleepNight)> = None;
        for (i, b) in week.iter().enumerate() {
            if !b.is_night() {
                continue;
            }
            let on = if b.crosses_midnight() { prev } else { date };
            if !b.falls_on(on) || (holiday(on).is_some() && !b.on_holidays) {
                continue;
            }
            let mut rng = self.rng(&b.id, on);
            if rng.chance(b.skip_chance()) {
                continue;
            }
            let mut bed = b.start.minutes() as i32 - if b.crosses_midnight() { DAY } else { 0 };
            let mut wake = b.end.minutes() as i32;
            if b.jitter_minutes > 0 {
                let j = b.jitter_minutes.min(MAX_JITTER) as i64;
                bed += rng.range_i64(-j, j) as i32;
                wake += rng.range_i64(-j, j) as i32;
            }
            let wake = wake.max(bed + 60);
            let mut s = seg(bed, wake, Activity::Sleep, b.title.trim());
            tag(std::slice::from_mut(&mut s), b);
            let rank = (b.priority(), i);
            if best.as_ref().is_none_or(|(r, _)| rank > *r) {
                best = Some((rank, SleepNight { bed, wake, seg: s }));
            }
        }
        best.map(|(_, n)| n)
    }

    /// What became of each block of her week on `date`: nights that start
    /// on it, and the other blocks.
    pub fn week_report(&self, date: NaiveDate) -> Vec<BlockDay> {
        let Some(week) = self.week() else {
            return Vec::new();
        };
        let (_, mut report) = self.week_day(week, date);
        let hol = holiday(date).is_some();
        for (index, b) in week.iter().enumerate() {
            if !b.is_night() || !b.falls_on(date) {
                continue;
            }
            // A night that starts on `date` ends on it or the day after.
            let ends_on = if b.crosses_midnight() {
                next_day(date)
            } else {
                date
            };
            let (s0, e0) = scheduled(b);
            let off = hol && !b.on_holidays;
            let rolled = !off && self.rng(&b.id, date).chance(b.skip_chance());
            let n = self.sleep_night(ends_on);
            let shift = if b.crosses_midnight() { DAY } else { 0 };
            let mine = n
                .as_ref()
                .filter(|n| n.seg.fixed.as_ref().is_some_and(|f| f.id == b.id));
            report.push(BlockDay {
                index,
                start: mine.map_or(s0, |n| n.bed + shift),
                end: mine.map_or(e0, |n| n.wake + shift),
                skipped: rolled,
                holiday: off,
                lost_to: match (&n, mine) {
                    (Some(other), None) if !off && !rolled => other
                        .seg
                        .fixed
                        .as_ref()
                        .and_then(|f| week.iter().position(|w| w.id == f.id))
                        .into_iter()
                        .collect(),
                    _ => Vec::new(),
                },
            });
        }
        report.sort_by_key(|r| (r.start, r.index));
        report
    }

    pub fn night(&self, date: NaiveDate) -> Night {
        let mut rng = self.rng("night", date);
        let base_dur = match self.profile.age_at(date) {
            0..=17 => 540.0,
            18..=25 => 480.0,
            26..=64 => 450.0,
            _ => 420.0,
        };
        let duration = rng
            .normal(base_dur, 20.0)
            .clamp(base_dur - 60.0, base_dur + 60.0)
            .round() as i32;
        let jitter = rng.normal(0.0, 10.0).clamp(-30.0, 30.0).round() as i32;
        let routine_work = rng.range_i64(30, 60) as i32;
        let routine_free = rng.range_i64(45, 90) as i32;
        let sleep_in = rng.range_i64(60, 120) as i32;
        let base = self.base_wake() + jitter;

        let (mut wake, routine, latest) = match self.day_kind(date) {
            DayKind::Work(w) => {
                let latest = w.leave_at - routine_work;
                (base.min(latest), routine_work, Some(latest))
            }
            DayKind::Free(kind, fixed) => {
                let mut w = base + sleep_in;
                if self.season(date) == Season::Summer {
                    w += 30;
                }
                if kind == FreeKind::Holiday(Holiday::NewYear) {
                    w += 90;
                }
                // A block of her week in the morning gets her up for it.
                let latest = fixed.map(|f| f.leave_at - routine_free);
                if let Some(l) = latest {
                    w = w.min(l);
                }
                (w, routine_free, latest)
            }
        };
        // A sleep block of her week sets the night; a block that starts
        // earlier than it allows gets her up in time.
        if let Some(n) = self.sleep_night(date) {
            let wake = latest.map_or(n.wake, |l| n.wake.min(l.max(n.bed + 60)));
            let wake = clampi(wake, 0, hm(20, 0));
            return Night {
                wake,
                routine,
                duration: wake - n.bed,
                sleep: Some(n.seg),
            };
        }
        // After work that ran past midnight she sleeps first.
        if let Some(prev) = self.day_kind(prev_day(date)).obligations() {
            let home = prev.end - DAY;
            if home > 0 {
                let rested = home + 30 + duration;
                let rested = latest.map_or(rested, |l| rested.min(l));
                wake = wake.max(rested).max(home + 20);
            }
        }
        Night {
            wake: clampi(wake, 0, hm(20, 0)),
            routine,
            duration,
            sleep: None,
        }
    }

    /// The awake stretch that starts on `date`.
    pub fn raw(&self, date: NaiveDate) -> Raw {
        let night = self.night(date);
        let next = self.night(next_day(date));
        let kind = self.day_kind(date);
        let wake = night.wake;
        let (work, free_kind) = match &kind {
            DayKind::Work(w) => (Some(w), None),
            DayKind::Free(k, _) => (None, Some(*k)),
        };
        // Work, or the blocks of her week on a free day.
        let ob = kind.obligations();
        let custom = self.week().is_some();
        let ob_end = ob.map_or(wake, |w| w.end);
        let bed = (next.wake + DAY - next.duration)
            .max(ob_end + 20)
            .max(wake + 240)
            .min(next.wake + DAY)
            .max(wake);

        let mut rng = self.rng("day", date);
        let season = self.season(date);
        let weekday = date.weekday();
        let soc = self.sociability();
        let mut tl = Timeline::new(wake, bed);

        if let Some(w) = ob {
            for s in &w.segs {
                tl.fill(s);
            }
        }

        let after_night_shift = self
            .day_kind(prev_day(date))
            .obligations()
            .is_some_and(|p| p.end > DAY);
        let routine_label = if after_night_shift {
            "getting up"
        } else if work.is_some() {
            "getting ready"
        } else {
            "slow morning"
        };
        let routine_end = tl
            .place(
                wake,
                bed,
                wake,
                wake,
                night.routine,
                1,
                Activity::MorningRoutine,
                routine_label,
            )
            .map_or(wake, |(_, e)| e);

        let wd_len = rng.range_i64(30, 60) as i32;
        let wd_label = pick(
            &mut rng,
            &["winding down", "getting ready for bed", "reading in bed"],
        );
        let wd_start = tl
            .place(
                routine_end,
                bed,
                bed - wd_len,
                bed - 10,
                wd_len,
                10,
                Activity::WindDown,
                wd_label,
            )
            .map_or(bed, |(s, _)| s);
        let (lo, hi) = (routine_end, wd_start);
        let free_day = work.is_none();
        let evening_from = work.and_then(|w| w.evening_from).unwrap_or(routine_end);
        // What a block of her week already covers today.
        let covers = |a: Activity| ob.is_some_and(|w| w.covers(a));
        // With several blocks she eats in a gap between them. One block a
        // day plans like the occupation did.
        let several = custom && ob.is_some_and(|w| w.spans.len() > 1);

        // Holidays.
        let mut social_done = covers(Activity::Social);
        let mut lunch_done =
            tl.has(|s| s.activity == Activity::Meal && s.start < hm(14, 30) && s.end > hm(11, 30));
        let mut dinner_done = ob.is_some_and(|w| w.had_dinner);
        match free_kind {
            Some(FreeKind::Holiday(Holiday::ChristmasEve)) if rng.chance(0.8) => {
                let len = rng.range_i64(180, 240) as i32;
                if tl
                    .place(
                        lo,
                        hi,
                        hm(19, 30),
                        hm(20, 30),
                        len,
                        90,
                        Activity::Social,
                        "having Christmas Eve dinner with family",
                    )
                    .is_some()
                {
                    social_done = true;
                    dinner_done = true;
                }
            }
            Some(FreeKind::Holiday(Holiday::Christmas)) if rng.chance(0.8) => {
                let len = rng.range_i64(180, 240) as i32;
                if tl
                    .place(
                        lo,
                        hi,
                        hm(12, 30),
                        hm(13, 30),
                        len,
                        90,
                        Activity::Social,
                        "having Christmas lunch with family",
                    )
                    .is_some()
                {
                    social_done = true;
                    lunch_done = true;
                }
            }
            Some(FreeKind::Holiday(Holiday::NewYearsEve)) if rng.chance(0.8) => {
                let len = rng.range_i64(240, 300) as i32;
                if tl
                    .place(
                        lo,
                        hi,
                        hm(21, 30),
                        hm(22, 30),
                        len,
                        120,
                        Activity::Social,
                        "at a New Year's Eve party",
                    )
                    .is_some()
                {
                    social_done = true;
                }
            }
            _ => {}
        }

        // A nap before the first night shift of a run.
        if let Some(w) = work
            && w.end > DAY + 120
            && wake < hm(12, 0)
        {
            let len = rng.range_i64(90, 150) as i32;
            tl.place(
                lo,
                hi,
                hm(15, 0),
                hm(17, 0),
                len,
                45,
                Activity::Sleep,
                "napping before the night shift",
            );
        }

        // Lunch.
        if !lunch_done && wake < hm(14, 0) {
            let at = hm(12, 30) + rng.range_i64(-30, 60) as i32;
            let len = rng.range_i64(30, 60) as i32;
            let placed = tl.place(
                lo,
                hi,
                at.max(routine_end),
                hm(15, 0),
                len,
                20,
                Activity::Meal,
                "lunch",
            );
            // Blocks of her week over lunchtime: she eats before them.
            if placed.is_none() && several {
                tl.place(
                    lo,
                    hi,
                    hm(11, 0).max(routine_end),
                    hm(15, 0),
                    len,
                    20,
                    Activity::Meal,
                    "lunch",
                );
            }
        }

        // Social plans.
        // Early sleepers eat earlier, late shifts push dinner back.
        let dinner_at = (hm(19, 30) + rng.range_i64(-30, 60) as i32)
            .min(hi - 45)
            .max(evening_from + 10);
        let social_base = match weekday {
            Weekday::Fri => 0.35,
            Weekday::Sat => 0.45,
            Weekday::Sun => 0.2,
            _ if free_day => 0.25,
            _ => 0.08,
        };
        let season_f = match season {
            Season::Winter => 0.7,
            Season::Summer => 1.3,
            _ => 1.0,
        };
        let social_len_f = match season {
            Season::Winter => 0.75,
            Season::Summer => 1.1,
            _ => 1.0,
        };
        let social =
            !social_done && rng.chance((social_base * (0.4 + 1.2 * soc) * season_f).min(0.9));
        let social_kind = rng.next_f64();
        let social_len = (rng.range_i64(120, 210) as f64 * social_len_f).round() as i32;
        let mut social_evening = false;
        if social {
            if free_day && social_kind < 0.35 {
                let label = pick(
                    &mut rng,
                    &[
                        "meeting friends for coffee",
                        "shopping with friends",
                        "at a friend's place",
                    ],
                );
                tl.place(
                    lo,
                    hi,
                    hm(15, 0),
                    hm(16, 30),
                    social_len.min(180),
                    60,
                    Activity::Social,
                    label,
                );
            } else if social_kind < 0.6 && !dinner_done && dinner_at <= hm(21, 0) {
                if tl
                    .place(
                        lo,
                        hi,
                        dinner_at,
                        dinner_at + 60,
                        social_len,
                        60,
                        Activity::Social,
                        "having dinner with friends",
                    )
                    .is_some()
                {
                    dinner_done = true;
                    social_evening = true;
                }
            } else {
                social_evening = true;
            }
        }

        // Dinner.
        let mut dinner_end = dinner_at;
        let mut ate = dinner_done;
        if !dinner_done && dinner_at <= hm(22, 0) {
            let len = rng.range_i64(30, 60) as i32;
            let label = if dinner_at > hm(21, 0) {
                "a late dinner"
            } else {
                "dinner"
            };
            if let Some((_, e)) = tl.place(
                lo,
                hi,
                dinner_at,
                dinner_at + 90,
                len,
                20,
                Activity::Meal,
                label,
            ) {
                dinner_end = e;
                ate = true;
            }
        }
        // Blocks of her week over dinnertime: she eats around them.
        if several
            && !ate
            && let Some((_, e)) = tl.place(
                lo,
                hi,
                hm(17, 30),
                hm(21, 30),
                40,
                20,
                Activity::Meal,
                "dinner",
            )
        {
            dinner_end = e;
        }

        if social && social_evening && !tl.has(|s| s.activity == Activity::Social) {
            let mut labels = vec![
                "out with friends",
                "having drinks with friends",
                "at a friend's place",
            ];
            if season == Season::Winter {
                labels.push("at the cinema with friends");
            }
            if weekday == Weekday::Sat {
                labels.push("at a party");
            }
            let label = pick(&mut rng, &labels);
            tl.place(
                lo,
                hi,
                dinner_end + 15,
                hm(21, 30),
                social_len,
                60,
                Activity::Social,
                label,
            );
        }

        // Exercise.
        if rng.chance(0.3) && !covers(Activity::Exercise) {
            let len = rng.range_i64(45, 75) as i32;
            let labels: &[&str] = match season {
                Season::Winter => &["at the gym", "at a yoga class"],
                Season::Summer => &["out for a run", "on a bike ride", "at the gym", "swimming"],
                _ => &["at the gym", "out for a run", "at a yoga class"],
            };
            let label = pick(&mut rng, labels);
            let morning = rng.chance(0.5);
            let placed = if free_day && morning {
                tl.place(
                    lo,
                    hi,
                    hm(9, 30),
                    hm(11, 30),
                    len,
                    30,
                    Activity::Exercise,
                    label,
                )
            } else if free_day {
                tl.place(
                    lo,
                    hi,
                    hm(16, 30),
                    hm(18, 30),
                    len,
                    30,
                    Activity::Exercise,
                    label,
                )
            } else {
                let at = evening_from + rng.range_i64(0, 30) as i32;
                tl.place(
                    lo,
                    hi,
                    at,
                    dinner_at - 30,
                    len,
                    30,
                    Activity::Exercise,
                    label,
                )
            };
            if placed.is_none() {
                tl.place(
                    lo,
                    hi,
                    dinner_end + 30,
                    hm(21, 30),
                    len,
                    30,
                    Activity::Exercise,
                    label,
                );
            }
        }

        // Hobbies.
        let hobbies: Vec<&str> = self
            .profile
            .hobbies
            .iter()
            .map(|h| h.trim())
            .filter(|h| !h.is_empty())
            .collect();
        if !hobbies.is_empty() && !covers(Activity::Hobby) {
            let p = if free_day { 0.75 } else { 0.45 };
            if rng.chance(p) {
                let len = rng.range_i64(45, 120) as i32;
                let label = pick(&mut rng, &hobbies);
                let placed = if free_day {
                    tl.place(
                        lo,
                        hi,
                        hm(14, 30),
                        hm(18, 0),
                        len,
                        30,
                        Activity::Hobby,
                        label,
                    )
                } else {
                    None
                };
                if placed.is_none() {
                    tl.place(lo, hi, dinner_end, hi - 30, len, 30, Activity::Hobby, label);
                }
            }
            if free_day && rng.chance(0.4) {
                let len = rng.range_i64(45, 90) as i32;
                let label = pick(&mut rng, &hobbies);
                tl.place(lo, hi, dinner_end, hi - 30, len, 30, Activity::Hobby, label);
            }
        }

        // Chores.
        let p_chores = match free_kind {
            Some(FreeKind::NoWork) => 0.8,
            Some(_) => 0.65,
            None => 0.3,
        };
        if rng.chance(p_chores) && !covers(Activity::Chores) {
            let len = rng.range_i64(20, 60) as i32;
            let label = pick(
                &mut rng,
                &[
                    "doing chores",
                    "doing laundry",
                    "grocery shopping",
                    "cleaning the apartment",
                    "running errands",
                ],
            );
            let placed = if free_day {
                tl.place(
                    lo,
                    hi,
                    routine_end,
                    hm(12, 0),
                    len,
                    20,
                    Activity::Chores,
                    label,
                )
            } else {
                None
            };
            if placed.is_none() {
                tl.place(
                    lo,
                    hi,
                    evening_from,
                    hm(21, 0),
                    len,
                    20,
                    Activity::Chores,
                    label,
                );
            }
        }

        let ctx = FreeCtx {
            free_day,
            day_off: free_kind == Some(FreeKind::DayOff),
            season,
            work_spans: ob.map(|w| w.spans.clone()).unwrap_or_default(),
        };
        let segs = tl.finish(|s, e| free_label(s, e, &ctx, &mut rng));
        Raw {
            wake,
            bed,
            segs,
            sleep_before: night.sleep,
            sleep_after: next.sleep,
        }
    }

    pub fn day_plan(&self, date: NaiveDate) -> DayPlan {
        let prev = self.raw(prev_day(date));
        let cur = self.raw(date);
        let wake = clampi(cur.wake, 0, DAY);
        let mut segs: Vec<Seg> = Vec::new();
        for s in &prev.segs {
            if s.end > DAY {
                push(
                    &mut segs,
                    (s.start - DAY).max(0),
                    (s.end - DAY).min(wake),
                    s,
                );
            }
        }
        let sleeping = seg(0, 0, Activity::Sleep, "sleeping");
        let prev_bed = clampi(prev.bed - DAY, 0, wake);
        push(
            &mut segs,
            prev_bed,
            wake,
            cur.sleep_before.as_ref().unwrap_or(&sleeping),
        );
        for s in &cur.segs {
            push(&mut segs, s.start.max(wake), s.end.min(DAY), s);
        }
        if cur.bed < DAY {
            push(
                &mut segs,
                cur.bed.max(wake),
                DAY,
                cur.sleep_after.as_ref().unwrap_or(&sleeping),
            );
        }
        self.to_blocks(date, segs)
    }

    /// Converts local segments to contiguous UTC blocks covering the day.
    fn to_blocks(&self, date: NaiveDate, mut segs: Vec<Seg>) -> DayPlan {
        segs.sort_by_key(|s| s.start);
        let (day_start, day_end) = day_bounds(self.tz, date);
        let mut blocks: Vec<Block> = Vec::new();
        let mut cursor = day_start;
        let mut covered = 0;
        for (i, s) in segs.iter().enumerate() {
            // Gaps should not happen; fill them with free time just in case.
            if s.start > covered {
                let end = local_minutes(self.tz, date, s.start)
                    .max(cursor)
                    .min(day_end);
                let gap = seg(0, 0, Activity::Free, "relaxing at home");
                self.push_block(&mut blocks, cursor, end, &gap);
                cursor = end;
            }
            let last = i + 1 == segs.len();
            let end = if last && s.end >= DAY {
                day_end
            } else {
                local_minutes(self.tz, date, s.end).max(cursor).min(day_end)
            };
            self.push_block(&mut blocks, cursor, end, s);
            cursor = end;
            covered = covered.max(s.end);
        }
        if cursor < day_end {
            let sleeping = seg(0, 0, Activity::Sleep, "sleeping");
            self.push_block(&mut blocks, cursor, day_end, &sleeping);
        }
        DayPlan {
            date,
            timezone: self.tz.name().to_string(),
            blocks,
        }
    }

    fn push_block(
        &self,
        blocks: &mut Vec<Block>,
        start: chrono::DateTime<chrono::Utc>,
        end: chrono::DateTime<chrono::Utc>,
        s: &Seg,
    ) {
        if end <= start {
            return;
        }
        let availability = s.avail.unwrap_or_else(|| self.availability(s.activity));
        if let Some(last) = blocks.last_mut()
            && last.activity == s.activity
            && last.label == s.label
            && last.fixed == s.fixed
            && last.availability == availability
            && last.end == start
        {
            last.end = end;
            return;
        }
        blocks.push(Block {
            start,
            end,
            activity: s.activity,
            label: s.label.clone(),
            availability,
            planned: None,
            fixed: s.fixed.clone(),
        });
    }
}

/// Appends `like` at `start..end`, joined to the last one when they match.
fn push(segs: &mut Vec<Seg>, start: i32, end: i32, like: &Seg) {
    if end <= start {
        return;
    }
    if let Some(last) = segs.last_mut()
        && last.same_as(like)
        && last.end == start
    {
        last.end = end;
        return;
    }
    segs.push(like.at(start, end));
}

/// Start and end of a block in local minutes without its jitter, commute
/// included.
fn scheduled(b: &WeekBlock) -> (i32, i32) {
    let s = b.start.minutes() as i32;
    let mut e = b.end.minutes() as i32;
    if e <= s {
        e += DAY;
    }
    let before = b.commute_before.min(MAX_COMMUTE) as i32;
    let after = b.commute_after.min(MAX_COMMUTE) as i32;
    if b.shape == Shape::Flexible {
        return (s, e);
    }
    (s - before, e + after)
}

/// How the way there is called, by what she goes to.
fn way_there(activity: Activity) -> &'static str {
    match activity {
        Activity::Work => "commuting to work",
        Activity::Study => "on the way to class",
        _ => "heading out",
    }
}

/// Commute, the block with a break in the middle when it lasts five hours
/// or more and has a break label, commute back.
fn fixed_job(
    start: i32,
    end: i32,
    (before, after): (i32, i32),
    label: &str,
    lunch_label: &str,
    activity: Activity,
    rng: &mut SplitMix64,
) -> Vec<Seg> {
    let mut out = Vec::new();
    if before > 0 {
        out.push(seg(
            start - before,
            start,
            Activity::Commute,
            way_there(activity),
        ));
    }
    let len = end - start;
    if len >= 300 && !lunch_label.is_empty() {
        let break_len = rng.range_i64(30, 60) as i32;
        let noon = hm(12, 30) + rng.range_i64(-30, 30) as i32;
        let (at, break_label) = if noon >= start + 120 && noon + break_len <= end - 60 {
            (noon, lunch_label)
        } else {
            let mid = start + (len - break_len) / 2;
            let l = if (hm(17, 30)..=hm(21, 0)).contains(&mid) {
                "dinner break"
            } else {
                "a break"
            };
            (mid, l)
        };
        out.push(seg(start, at, activity, label));
        out.push(seg(at, at + break_len, Activity::Meal, break_label));
        out.push(seg(at + break_len, end, activity, label));
    } else {
        out.push(seg(start, end, activity, label));
    }
    if after > 0 {
        out.push(seg(end, end + after, Activity::Commute, "on the way home"));
    }
    out
}

/// Classes in the morning, lunch, then lectures, the library or study at
/// home. `label` names the classes.
fn student(
    start: i32,
    end: i32,
    (before, after): (i32, i32),
    label: &str,
    rng: &mut SplitMix64,
) -> Vec<Seg> {
    let mut out = Vec::new();
    if before > 0 {
        out.push(seg(
            start - before,
            start,
            Activity::Commute,
            "on the way to class",
        ));
    }
    let class_end = clampi(hm(13, 0) + rng.range_i64(-30, 60) as i32, start + 90, end);
    out.push(seg(start, class_end, Activity::Study, label));
    let lunch_end = class_end + 40;
    if lunch_end + 30 <= end {
        out.push(seg(
            class_end,
            lunch_end,
            Activity::Meal,
            "lunch at the canteen",
        ));
        let r = rng.next_f64();
        if r < 0.4 {
            out.push(seg(lunch_end, end, Activity::Study, label));
        } else if r < 0.75 {
            out.push(seg(
                lunch_end,
                end,
                Activity::Study,
                "studying at the library",
            ));
        } else {
            let home = lunch_end + after;
            if after > 0 {
                out.push(seg(lunch_end, home, Activity::Commute, "on the way home"));
            }
            if home < end {
                out.push(seg(home, end, Activity::Study, "studying at home"));
            }
            return out;
        }
        if after > 0 {
            out.push(seg(end, end + after, Activity::Commute, "on the way home"));
        }
    } else if after > 0 {
        out.push(seg(
            class_end,
            class_end + after,
            Activity::Commute,
            "on the way home",
        ));
    }
    out
}

struct FreeCtx {
    free_day: bool,
    day_off: bool,
    season: Season,
    /// From leaving home to getting back, one per block.
    work_spans: Vec<(i32, i32)>,
}

const AT_HOME: &[&str] = &[
    "relaxing at home",
    "taking it easy",
    "reading on the couch",
    "scrolling on the phone",
];

fn free_label(start: i32, end: i32, ctx: &FreeCtx, rng: &mut SplitMix64) -> String {
    let at_work = ctx
        .work_spans
        .iter()
        .any(|(s, e)| start >= *s && start < *e);
    let options: &[&str] = if start >= DAY || start < hm(4, 0) {
        &["staying up late"]
    } else if at_work {
        &["taking a break"]
    } else if start < hm(11, 0) {
        if ctx.day_off {
            &["enjoying a day off"]
        } else if ctx.free_day {
            &["having a lazy morning at home"]
        } else if end - start <= 45 {
            &["having coffee at home"]
        } else {
            AT_HOME
        }
    } else if start < hm(17, 0) {
        if ctx.day_off {
            &["enjoying a day off", "relaxing at home"]
        } else {
            AT_HOME
        }
    } else {
        match ctx.season {
            Season::Winter => &[
                "staying in under a blanket",
                "watching a series",
                "relaxing at home",
            ],
            Season::Summer => &[
                "relaxing on the balcony",
                "watching a series",
                "relaxing at home",
            ],
            _ => &[
                "relaxing at home",
                "watching a series",
                "browsing the internet",
            ],
        }
    };
    pick(rng, options).to_string()
}

fn pick<'s>(rng: &mut SplitMix64, options: &[&'s str]) -> &'s str {
    if options.is_empty() {
        return "free time";
    }
    let i = rng.range_i64(0, options.len() as i64 - 1) as usize;
    options.get(i).copied().unwrap_or(options[0])
}

fn unit(v: f64, default: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        default
    }
}
