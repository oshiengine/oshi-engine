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

use crate::activity::{Activity, Block, DayPlan};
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

#[derive(Debug, Clone)]
pub(crate) struct Seg {
    pub start: i32,
    pub end: i32,
    pub activity: Activity,
    pub label: String,
}

fn seg(start: i32, end: i32, activity: Activity, label: &str) -> Seg {
    Seg {
        start,
        end,
        activity,
        label: label.to_string(),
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
}

#[derive(Debug, Clone)]
pub(crate) enum DayKind {
    Work(WorkDay),
    Free(FreeKind),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Night {
    /// Wake time on the planned date.
    pub wake: i32,
    pub routine: i32,
    /// Length of the sleep that ends at `wake`.
    pub duration: i32,
}

/// One awake stretch: `segs` cover `[wake, bed)` without gaps.
#[derive(Debug, Clone)]
pub(crate) struct Raw {
    pub wake: i32,
    pub bed: i32,
    pub segs: Vec<Seg>,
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

    /// Adds `[start, end)` wherever it is still free.
    fn fill(&mut self, start: i32, end: i32, activity: Activity, label: &str) {
        for (s, e) in self.gaps(start, end) {
            self.insert(seg(s, e, activity, label));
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

    pub fn day_kind(&self, date: NaiveDate) -> DayKind {
        let occ = &self.profile.occupation;
        if let Some(h) = holiday(date) {
            return DayKind::Free(FreeKind::Holiday(h));
        }
        if occ.kind == OccupationKind::Unemployed {
            return DayKind::Free(FreeKind::NoWork);
        }
        if !occ.work_days.contains(&date.weekday()) {
            return DayKind::Free(FreeKind::Rest);
        }
        let mut rng = self.rng("work", date);
        if rng.chance(0.03) {
            return DayKind::Free(FreeKind::DayOff);
        }
        DayKind::Work(self.work_day(date, &mut rng))
    }

    fn work_day(&self, date: NaiveDate, rng: &mut SplitMix64) -> WorkDay {
        let occ = &self.profile.occupation;
        let start = occ.start.minutes() as i32;
        let mut end = occ.end.minutes() as i32;
        if end <= start {
            end += DAY;
        }
        let commute = (occ.commute_minutes.min(240)) as i32;
        let segs = match occ.kind {
            OccupationKind::Office | OccupationKind::Unemployed => fixed_job(
                start,
                end,
                commute,
                "at the office",
                "lunch break",
                Activity::Work,
                rng,
            ),
            OccupationKind::Remote => fixed_job(
                start,
                end,
                0,
                "working from home",
                "lunch at home",
                Activity::Work,
                rng,
            ),
            OccupationKind::Student => student(start, end, commute, rng),
            OccupationKind::Shift => self.shift(date, commute, rng),
            OccupationKind::Freelance => self.flexible("doing freelance work", rng),
            OccupationKind::Creative => self.flexible("working on a creative project", rng),
        };
        let leave_at = segs.first().map(|s| s.start).unwrap_or(start);
        let end = segs.last().map(|s| s.end).unwrap_or(end);
        let had_dinner = segs
            .iter()
            .any(|s| s.activity == Activity::Meal && (hm(17, 0)..=hm(21, 30)).contains(&s.start));
        WorkDay {
            segs,
            leave_at,
            end,
            had_dinner,
        }
    }

    /// Morning, afternoon and night shifts rotate by ISO week.
    fn shift(&self, date: NaiveDate, commute: i32, rng: &mut SplitMix64) -> Vec<Seg> {
        let week = date.iso_week().week() as u64;
        let (start, end, label) = match (week + self.profile.seed % 3) % 3 {
            0 => (hm(6, 0), hm(14, 0), "on the morning shift"),
            1 => (hm(14, 0), hm(22, 0), "on the afternoon shift"),
            _ => (hm(22, 0), DAY + hm(6, 0), "on the night shift"),
        };
        fixed_job(start, end, commute, label, "a break", Activity::Work, rng)
    }

    /// Two to four blocks, four to seven hours in total, at home.
    fn flexible(&self, label: &str, rng: &mut SplitMix64) -> Vec<Seg> {
        let total = rng.range_i64(240, 420) as f64;
        let n = rng.range_i64(2, 4) as usize;
        let weights: Vec<f64> = (0..n).map(|_| rng.range_f64(0.6, 1.4)).collect();
        let sum: f64 = weights.iter().sum::<f64>().max(1e-6);
        let mut t = (self.base_wake() + 90 + rng.range_i64(0, 60) as i32).max(hm(8, 0));
        let mut out = Vec::new();
        for w in weights {
            if t >= hm(21, 0) {
                break;
            }
            let len = ((total * w / sum).round() as i32).max(45);
            let e = (t + len).min(hm(22, 0));
            out.push(seg(t, e, Activity::Work, label));
            t = e + rng.range_i64(30, 90) as i32;
        }
        out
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
            DayKind::Free(kind) => {
                let mut w = base + sleep_in;
                if self.season(date) == Season::Summer {
                    w += 30;
                }
                if kind == FreeKind::Holiday(Holiday::NewYear) {
                    w += 90;
                }
                (w, routine_free, None)
            }
        };
        // After work that ran past midnight she sleeps first.
        if let DayKind::Work(prev) = self.day_kind(prev_day(date)) {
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
            DayKind::Free(k) => (None, Some(*k)),
        };
        let ob_end = work.map_or(wake, |w| w.end);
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

        if let Some(w) = work {
            for s in &w.segs {
                tl.fill(s.start, s.end, s.activity, &s.label);
            }
        }

        let after_night_shift =
            matches!(self.day_kind(prev_day(date)), DayKind::Work(p) if p.end > DAY);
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
        let evening_from = match work {
            Some(w) if w.end <= DAY => w.end,
            _ => routine_end,
        };

        // Holidays.
        let mut social_done = false;
        let mut lunch_done =
            tl.has(|s| s.activity == Activity::Meal && s.start < hm(14, 30) && s.end > hm(11, 30));
        let mut dinner_done = work.is_some_and(|w| w.had_dinner);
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
            tl.place(
                lo,
                hi,
                at.max(routine_end),
                hm(15, 0),
                len,
                20,
                Activity::Meal,
                "lunch",
            );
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
            }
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
        if rng.chance(0.3) {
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
        if !hobbies.is_empty() {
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
        if rng.chance(p_chores) {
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
            work_span: work.map(|w| (w.leave_at, w.end)),
        };
        let segs = tl.finish(|s, e| free_label(s, e, &ctx, &mut rng));
        Raw { wake, bed, segs }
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
                    s.activity,
                    &s.label,
                );
            }
        }
        let prev_bed = clampi(prev.bed - DAY, 0, wake);
        push(&mut segs, prev_bed, wake, Activity::Sleep, "sleeping");
        for s in &cur.segs {
            push(
                &mut segs,
                s.start.max(wake),
                s.end.min(DAY),
                s.activity,
                &s.label,
            );
        }
        if cur.bed < DAY {
            push(
                &mut segs,
                cur.bed.max(wake),
                DAY,
                Activity::Sleep,
                "sleeping",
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
                self.push_block(&mut blocks, cursor, end, Activity::Free, "relaxing at home");
                cursor = end;
            }
            let last = i + 1 == segs.len();
            let end = if last && s.end >= DAY {
                day_end
            } else {
                local_minutes(self.tz, date, s.end).max(cursor).min(day_end)
            };
            self.push_block(&mut blocks, cursor, end, s.activity, &s.label);
            cursor = end;
            covered = covered.max(s.end);
        }
        if cursor < day_end {
            self.push_block(&mut blocks, cursor, day_end, Activity::Sleep, "sleeping");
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
        activity: Activity,
        label: &str,
    ) {
        if end <= start {
            return;
        }
        if let Some(last) = blocks.last_mut()
            && last.activity == activity
            && last.label == label
            && last.end == start
        {
            last.end = end;
            return;
        }
        blocks.push(Block {
            start,
            end,
            activity,
            label: label.to_string(),
            availability: self.availability(activity),
            planned: None,
        });
    }
}

fn push(segs: &mut Vec<Seg>, start: i32, end: i32, activity: Activity, label: &str) {
    if end <= start {
        return;
    }
    if let Some(last) = segs.last_mut()
        && last.activity == activity
        && last.label == label
        && last.end == start
    {
        last.end = end;
        return;
    }
    segs.push(seg(start, end, activity, label));
}

/// Commute, work with a break in the middle, commute back.
fn fixed_job(
    start: i32,
    end: i32,
    commute: i32,
    label: &str,
    lunch_label: &str,
    activity: Activity,
    rng: &mut SplitMix64,
) -> Vec<Seg> {
    let mut out = Vec::new();
    if commute > 0 {
        out.push(seg(
            start - commute,
            start,
            Activity::Commute,
            "commuting to work",
        ));
    }
    let len = end - start;
    if len >= 300 {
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
    if commute > 0 {
        out.push(seg(
            end,
            end + commute,
            Activity::Commute,
            "on the way home",
        ));
    }
    out
}

/// Classes in the morning, lunch, then lectures, the library or study at home.
fn student(start: i32, end: i32, commute: i32, rng: &mut SplitMix64) -> Vec<Seg> {
    let mut out = Vec::new();
    if commute > 0 {
        out.push(seg(
            start - commute,
            start,
            Activity::Commute,
            "on the way to class",
        ));
    }
    let class_end = clampi(hm(13, 0) + rng.range_i64(-30, 60) as i32, start + 90, end);
    out.push(seg(start, class_end, Activity::Study, "in class"));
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
            out.push(seg(lunch_end, end, Activity::Study, "in class"));
        } else if r < 0.75 {
            out.push(seg(
                lunch_end,
                end,
                Activity::Study,
                "studying at the library",
            ));
        } else {
            let home = lunch_end + commute;
            if commute > 0 {
                out.push(seg(lunch_end, home, Activity::Commute, "on the way home"));
            }
            if home < end {
                out.push(seg(home, end, Activity::Study, "studying at home"));
            }
            return out;
        }
        if commute > 0 {
            out.push(seg(
                end,
                end + commute,
                Activity::Commute,
                "on the way home",
            ));
        }
    } else if commute > 0 {
        out.push(seg(
            class_end,
            class_end + commute,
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
    /// From leaving home to getting back, on work days.
    work_span: Option<(i32, i32)>,
}

const AT_HOME: &[&str] = &[
    "relaxing at home",
    "taking it easy",
    "reading on the couch",
    "scrolling on the phone",
];

fn free_label(start: i32, end: i32, ctx: &FreeCtx, rng: &mut SplitMix64) -> String {
    let at_work = ctx.work_span.is_some_and(|(s, e)| start >= s && start < e);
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
