//! Clock abstraction. Every time-dependent algorithm (life simulation,
//! stance timers, emotion decay) reads time through [`Clock`] so it can run
//! on simulated time, e.g. `oshi life preview` fast-forwards a week.

use std::sync::{Arc, Mutex};

use chrono::offset::LocalResult;
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone, Utc};

pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> DateTime<Utc>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// Clock that only moves when told to. Used for previews and simulations.
#[derive(Debug, Clone)]
pub struct ManualClock {
    inner: Arc<Mutex<DateTime<Utc>>>,
}

impl ManualClock {
    pub fn new(start: DateTime<Utc>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(start)),
        }
    }

    pub fn set(&self, t: DateTime<Utc>) {
        *self.inner.lock().unwrap_or_else(|e| e.into_inner()) = t;
    }

    pub fn advance(&self, d: Duration) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        *g += d;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> DateTime<Utc> {
        *self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub type SharedClock = Arc<dyn Clock>;

pub fn system_clock() -> SharedClock {
    Arc::new(SystemClock)
}

/// A local wall-clock time as an instant. Ambiguous times (clocks going
/// back) take the earlier instant. Times in a spring-forward gap move
/// forward until they exist, one hour first.
pub fn resolve_local(tz: chrono_tz::Tz, naive: NaiveDateTime) -> DateTime<Utc> {
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(t) => t.with_timezone(&Utc),
        LocalResult::Ambiguous(a, _) => a.with_timezone(&Utc),
        LocalResult::None => {
            for shift in [60, 30, 90, 120, 180] {
                let Some(shifted) = naive.checked_add_signed(Duration::minutes(shift)) else {
                    continue;
                };
                if let Some(t) = tz.from_local_datetime(&shifted).earliest() {
                    return t.with_timezone(&Utc);
                }
            }
            naive.and_utc()
        }
    }
}

/// [`resolve_local`] for a date and a clock time; `None` when the hour or
/// minute is out of range.
pub fn local_at(tz: chrono_tz::Tz, date: NaiveDate, h: u32, m: u32) -> Option<DateTime<Utc>> {
    let time = NaiveTime::from_hms_opt(h, m, 0)?;
    Some(resolve_local(tz, date.and_time(time)))
}

/// Furthest ahead [`after_minutes`] goes: 60 days.
pub const MAX_AHEAD_MINUTES: f64 = 60.0 * 24.0 * 60.0;

/// `now` plus `minutes`, rounded to the minute. `None` for numbers that
/// are not finite, are negative or go past [`MAX_AHEAD_MINUTES`], so text
/// like "in 1e30 minutes" cannot overflow the time math.
pub fn after_minutes(now: DateTime<Utc>, minutes: f64) -> Option<DateTime<Utc>> {
    if !minutes.is_finite() || !(0.0..=MAX_AHEAD_MINUTES).contains(&minutes) {
        return None;
    }
    now.checked_add_signed(TimeDelta::try_minutes(minutes.round() as i64)?)
}
