//! Reading iCalendar text (RFC 5545). Only VEVENTs, and only the
//! properties the engine uses. Alarms and other components are skipped.

use std::str::FromStr;

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;

/// Events read from one text, at most. Bigger calendars are cut.
pub const MAX_EVENTS: usize = 20_000;

/// A date or time as written in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// All-day: a date without a time.
    Date(NaiveDate),
    /// A wall-clock time without a zone; read in the owner's zone.
    Floating(NaiveDateTime),
    Utc(DateTime<Utc>),
    Zoned(NaiveDateTime, Tz),
}

impl When {
    pub fn is_date(&self) -> bool {
        matches!(self, When::Date(_))
    }

    /// The instant. Dates are the start of the day and floating times are
    /// read in `floating`.
    pub fn to_utc(&self, floating: Tz) -> DateTime<Utc> {
        match *self {
            When::Date(d) => local(floating, d.and_time(NaiveTime::MIN)),
            When::Floating(n) => local(floating, n),
            When::Utc(t) => t,
            When::Zoned(n, tz) => local(tz, n),
        }
    }
}

/// A wall-clock time in `tz`. A time in a DST gap moves forward an hour.
pub fn local(tz: Tz, n: NaiveDateTime) -> DateTime<Utc> {
    tz.from_local_datetime(&n)
        .earliest()
        .or_else(|| tz.from_local_datetime(&(n + Duration::hours(1))).earliest())
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or_else(|| Utc.from_utc_datetime(&n))
}

/// One VEVENT as written: a single event, a recurring series, or a
/// changed instance of a series (`recurrence_id`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawEvent {
    pub uid: String,
    pub summary: String,
    pub location: String,
    pub description: String,
    pub start: Option<When>,
    pub end: Option<When>,
    pub duration: Option<Duration>,
    /// The RRULE value, e.g. `FREQ=WEEKLY;BYDAY=MO`.
    pub rrule: Option<String>,
    pub rdates: Vec<When>,
    pub exdates: Vec<When>,
    pub recurrence_id: Option<When>,
    pub cancelled: bool,
    /// TRANSP:TRANSPARENT, the time is not blocked.
    pub transparent: bool,
}

/// Every VEVENT in `text`, which may hold several VCALENDARs.
pub fn parse(text: &str) -> Vec<RawEvent> {
    let mut out = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut cur: Option<RawEvent> = None;
    for line in unfold(text) {
        let Some(p) = split(&line) else { continue };
        match p.name.as_str() {
            "BEGIN" => {
                let comp = p.value.trim().to_ascii_uppercase();
                if comp == "VEVENT" && cur.is_none() {
                    cur = Some(RawEvent::default());
                }
                stack.push(comp);
            }
            "END" => {
                let comp = p.value.trim().to_ascii_uppercase();
                // Pop up to the matching BEGIN, so a missing END does not stick.
                while let Some(top) = stack.pop() {
                    if top == comp {
                        break;
                    }
                }
                if comp == "VEVENT"
                    && let Some(ev) = cur.take()
                    && out.len() < MAX_EVENTS
                {
                    out.push(ev);
                }
            }
            _ if stack.last().map(String::as_str) == Some("VEVENT") => {
                if let Some(ev) = cur.as_mut() {
                    apply(ev, &p);
                }
            }
            _ => {}
        }
    }
    out
}

fn apply(ev: &mut RawEvent, p: &Prop<'_>) {
    match p.name.as_str() {
        "UID" => ev.uid = p.value.trim().to_string(),
        "SUMMARY" => ev.summary = text(p.value),
        "LOCATION" => ev.location = text(p.value),
        "DESCRIPTION" => ev.description = text(p.value),
        "DTSTART" => ev.start = when(p.value, &p.params),
        "DTEND" => ev.end = when(p.value, &p.params),
        "DURATION" => ev.duration = parse_duration(p.value),
        "RRULE" => ev.rrule = Some(p.value.trim().to_string()),
        "RDATE" => ev.rdates.extend(whens(p.value, &p.params)),
        "EXDATE" => ev.exdates.extend(whens(p.value, &p.params)),
        "RECURRENCE-ID" => ev.recurrence_id = when(p.value, &p.params),
        "STATUS" => ev.cancelled = p.value.trim().eq_ignore_ascii_case("CANCELLED"),
        "TRANSP" => ev.transparent = p.value.trim().eq_ignore_ascii_case("TRANSPARENT"),
        _ => {}
    }
}

/// Joins folded lines: a line starting with a space or tab continues the
/// one before.
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rest) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t'))
            && let Some(last) = out.last_mut()
        {
            last.push_str(rest);
            continue;
        }
        if !line.is_empty() {
            out.push(line.to_string());
        }
    }
    out
}

struct Prop<'a> {
    name: String,
    params: Vec<(String, String)>,
    value: &'a str,
}

/// `NAME;PARAM=x;PARAM="y:z":value`
fn split(line: &str) -> Option<Prop<'_>> {
    let mut quoted = false;
    let mut colon = None;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let mut parts = Vec::new();
    let mut cur = String::new();
    quoted = false;
    for c in line[..colon].chars() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    let name = parts.first()?.trim().to_ascii_uppercase();
    let params = parts[1..]
        .iter()
        .filter_map(|p| {
            p.split_once('=')
                .map(|(k, v)| (k.trim().to_ascii_uppercase(), v.trim().to_string()))
        })
        .collect();
    Some(Prop {
        name,
        params,
        value: &line[colon + 1..],
    })
}

fn param<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// TEXT values: `\n`, `\,`, `\;` and `\\`.
fn text(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

fn whens(value: &str, params: &[(String, String)]) -> Vec<When> {
    value.split(',').filter_map(|v| when(v, params)).collect()
}

fn when(value: &str, params: &[(String, String)]) -> Option<When> {
    let v = value.trim();
    let date_only = param(params, "VALUE").is_some_and(|x| x.eq_ignore_ascii_case("DATE"))
        || (v.len() == 8 && v.bytes().all(|b| b.is_ascii_digit()));
    if date_only {
        return NaiveDate::parse_from_str(v.get(..8)?, "%Y%m%d")
            .ok()
            .map(When::Date);
    }
    let (body, utc) = match v.strip_suffix('Z').or_else(|| v.strip_suffix('z')) {
        Some(b) => (b, true),
        None => (v, false),
    };
    let n = NaiveDateTime::parse_from_str(body, "%Y%m%dT%H%M%S")
        .or_else(|_| NaiveDateTime::parse_from_str(body, "%Y%m%dT%H%M"))
        .ok()?;
    if utc {
        return Some(When::Utc(Utc.from_utc_datetime(&n)));
    }
    Some(match param(params, "TZID").and_then(tz_from_id) {
        Some(tz) => When::Zoned(n, tz),
        None => When::Floating(n),
    })
}

/// IANA names, the `/mozilla.org/.../Europe/Berlin` style, and the common
/// Windows names Outlook writes.
pub fn tz_from_id(id: &str) -> Option<Tz> {
    let id = id.trim().trim_matches('"');
    if let Ok(tz) = Tz::from_str(id) {
        return Some(tz);
    }
    let parts: Vec<&str> = id.split('/').filter(|p| !p.is_empty()).collect();
    for n in [3, 2, 1] {
        if parts.len() >= n
            && let Ok(tz) = Tz::from_str(&parts[parts.len() - n..].join("/"))
        {
            return Some(tz);
        }
    }
    let windows = match id {
        "UTC" | "Coordinated Universal Time" | "GMT" => "UTC",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Romance Standard Time" => "Europe/Paris",
        "Central Europe Standard Time" => "Europe/Budapest",
        "Central European Standard Time" => "Europe/Warsaw",
        "GMT Standard Time" => "Europe/London",
        "E. Europe Standard Time" => "Europe/Chisinau",
        "FLE Standard Time" => "Europe/Kiev",
        "GTB Standard Time" => "Europe/Bucharest",
        "Russian Standard Time" => "Europe/Moscow",
        "Eastern Standard Time" => "America/New_York",
        "Central Standard Time" => "America/Chicago",
        "Mountain Standard Time" => "America/Denver",
        "Pacific Standard Time" => "America/Los_Angeles",
        "E. South America Standard Time" => "America/Sao_Paulo",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "Korea Standard Time" => "Asia/Seoul",
        "China Standard Time" => "Asia/Shanghai",
        "Singapore Standard Time" => "Asia/Singapore",
        "India Standard Time" => "Asia/Kolkata",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "New Zealand Standard Time" => "Pacific/Auckland",
        _ => return None,
    };
    Tz::from_str(windows).ok()
}

/// `P1D`, `PT1H30M`, `P2W`, `-PT15M`.
pub fn parse_duration(v: &str) -> Option<Duration> {
    let v = v.trim();
    let (neg, v) = match v.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, v.strip_prefix('+').unwrap_or(v)),
    };
    let v = v.strip_prefix('P')?;
    let mut total: i64 = 0;
    let mut num = String::new();
    let mut time = false;
    for c in v.chars() {
        match c {
            'T' => time = true,
            '0'..='9' => num.push(c),
            'W' | 'D' | 'H' | 'M' | 'S' => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                let unit = match (c, time) {
                    ('W', false) => 604_800,
                    ('D', false) => 86_400,
                    ('H', true) => 3_600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
                total = total.checked_add(n.checked_mul(unit)?)?;
            }
            _ => return None,
        }
    }
    if !num.is_empty() {
        return None;
    }
    Some(Duration::seconds(if neg { -total } else { total }))
}
