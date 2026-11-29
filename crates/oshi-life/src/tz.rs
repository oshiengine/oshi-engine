use chrono::offset::LocalResult;
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;

/// Local wall-clock minutes after midnight of `date` as a UTC instant.
/// Minutes past 1440 roll into the next days.
pub(crate) fn local_minutes(tz: Tz, date: NaiveDate, minutes: i32) -> DateTime<Utc> {
    let midnight = date.and_time(NaiveTime::MIN);
    let naive = midnight
        .checked_add_signed(Duration::minutes(minutes as i64))
        .unwrap_or(midnight);
    resolve(tz, naive)
}

/// Ambiguous times (clocks going back) take the earlier instant. Times in a
/// spring-forward gap move forward until they exist, one hour first.
pub(crate) fn resolve(tz: Tz, naive: NaiveDateTime) -> DateTime<Utc> {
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

/// Local midnight-to-midnight span of `date` in UTC.
pub(crate) fn day_bounds(tz: Tz, date: NaiveDate) -> (DateTime<Utc>, DateTime<Utc>) {
    (local_minutes(tz, date, 0), local_minutes(tz, date, 1440))
}

/// City part of an IANA name: "America/New_York" becomes "New York".
pub(crate) fn city(tz_name: &str) -> String {
    tz_name
        .rsplit('/')
        .next()
        .unwrap_or(tz_name)
        .replace('_', " ")
}

pub(crate) fn prev_day(d: NaiveDate) -> NaiveDate {
    d.pred_opt().unwrap_or(d)
}

pub(crate) fn next_day(d: NaiveDate) -> NaiveDate {
    d.succ_opt().unwrap_or(d)
}
