//! Calendars people connect, the events read from them, the follow-ups
//! she sent about them, and the feed links of her own schedule.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::ids::UserId;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::util::{SqlResultExt, fmt_ts, opt_ts, parse_id, parse_ts};

/// One calendar of a CalDAV account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubCalendar {
    pub url: String,
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarSource {
    pub id: String,
    pub user_id: UserId,
    /// `ics` (a calendar link, including Google's secret address) or `caldav`.
    pub kind: String,
    pub name: String,
    pub url: String,
    pub username: String,
    /// The password or app password. Never sent out by the API.
    #[serde(skip_serializing, default)]
    pub secret: String,
    /// CalDAV: the calendars found on the account.
    pub calendars: Vec<SubCalendar>,
    pub enabled: bool,
    /// Added by an admin: may reach private addresses (a home server).
    pub allow_private: bool,
    pub created_at: DateTime<Utc>,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub event_count: i64,
}

fn row_source(r: &Row<'_>) -> rusqlite::Result<CalendarSource> {
    let uid: String = r.get("user_id")?;
    let created: String = r.get("created_at")?;
    let cals: String = r.get("calendars")?;
    Ok(CalendarSource {
        id: r.get("id")?,
        user_id: parse_id(&uid)?,
        kind: r.get("kind")?,
        name: r.get("name")?,
        url: r.get("url")?,
        username: r.get("username")?,
        secret: r.get("secret")?,
        calendars: serde_json::from_str(&cals).unwrap_or_default(),
        enabled: r.get::<_, i64>("enabled")? != 0,
        allow_private: r.get::<_, i64>("allow_private")? != 0,
        created_at: parse_ts(&created),
        last_sync_at: opt_ts(r.get("last_sync_at")?),
        last_error: r.get("last_error")?,
        event_count: r.get("event_count")?,
    })
}

pub fn insert_source(c: &Connection, s: &CalendarSource) -> Result<()> {
    c.execute(
        "INSERT INTO calendar_sources (id, user_id, kind, name, url, username, secret, calendars, enabled, allow_private, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            s.id,
            s.user_id.to_string(),
            s.kind,
            s.name,
            s.url,
            s.username,
            s.secret,
            serde_json::to_string(&s.calendars).unwrap_or_else(|_| "[]".into()),
            s.enabled as i64,
            s.allow_private as i64,
            fmt_ts(&s.created_at)
        ],
    )
    .db()?;
    Ok(())
}

/// Saves the editable fields: name, url, credentials, calendars, enabled.
pub fn update_source(c: &Connection, s: &CalendarSource) -> Result<()> {
    c.execute(
        "UPDATE calendar_sources SET name = ?2, url = ?3, username = ?4, secret = ?5, calendars = ?6, enabled = ?7
         WHERE id = ?1",
        params![
            s.id,
            s.name,
            s.url,
            s.username,
            s.secret,
            serde_json::to_string(&s.calendars).unwrap_or_else(|_| "[]".into()),
            s.enabled as i64
        ],
    )
    .db()?;
    Ok(())
}

pub fn get_source(c: &Connection, id: &str) -> Result<Option<CalendarSource>> {
    c.query_row(
        "SELECT * FROM calendar_sources WHERE id = ?1",
        [id],
        row_source,
    )
    .optional()
    .db()
}

/// All sources, or those of one user, oldest first.
pub fn list_sources(c: &Connection, user: Option<&UserId>) -> Result<Vec<CalendarSource>> {
    let (sql, arg) = match user {
        Some(u) => (
            "SELECT * FROM calendar_sources WHERE user_id = ?1 ORDER BY created_at",
            Some(u.to_string()),
        ),
        None => ("SELECT * FROM calendar_sources ORDER BY created_at", None),
    };
    let mut st = c.prepare(sql).db()?;
    let rows = match arg {
        Some(a) => st.query_map([a], row_source).db()?,
        None => st.query_map([], row_source).db()?,
    };
    rows.collect::<rusqlite::Result<Vec<_>>>().db()
}

pub fn delete_source(c: &Connection, id: &str) -> Result<bool> {
    let n = c
        .execute("DELETE FROM calendar_sources WHERE id = ?1", [id])
        .db()?;
    Ok(n == 1)
}

/// Records a read: when, what went wrong, how many events came.
pub fn mark_synced(
    c: &Connection,
    id: &str,
    at: DateTime<Utc>,
    error: Option<&str>,
    count: Option<i64>,
) -> Result<()> {
    c.execute(
        "UPDATE calendar_sources SET last_sync_at = ?2, last_error = ?3,
         event_count = COALESCE(?4, event_count) WHERE id = ?1",
        params![id, fmt_ts(&at), error, count],
    )
    .db()?;
    Ok(())
}

/// An event at one time, as she knows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub source_id: String,
    pub user_id: UserId,
    pub uid: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub all_day: bool,
    pub recurring: bool,
    pub summary: String,
    pub location: String,
    pub description: String,
}

impl CalendarEvent {
    /// Identifies one occurrence, for follow-ups.
    pub fn key(&self) -> String {
        format!("{}@{}", self.uid, self.start.timestamp())
    }
}

fn row_event(r: &Row<'_>) -> rusqlite::Result<CalendarEvent> {
    let uid: String = r.get("user_id")?;
    let s: String = r.get("start_at")?;
    let e: String = r.get("end_at")?;
    Ok(CalendarEvent {
        source_id: r.get("source_id")?,
        user_id: parse_id(&uid)?,
        uid: r.get("uid")?,
        start: parse_ts(&s),
        end: parse_ts(&e),
        all_day: r.get::<_, i64>("all_day")? != 0,
        recurring: r.get::<_, i64>("recurring")? != 0,
        summary: r.get("summary")?,
        location: r.get("location")?,
        description: r.get("description")?,
    })
}

/// Replaces every event of a source.
pub fn replace_events(c: &Connection, source: &str, events: &[CalendarEvent]) -> Result<()> {
    let tx = c.unchecked_transaction().db()?;
    tx.execute("DELETE FROM calendar_events WHERE source_id = ?1", [source])
        .db()?;
    {
        let mut st = tx
            .prepare(
                "INSERT OR REPLACE INTO calendar_events
                 (source_id, user_id, uid, start_at, end_at, all_day, recurring, summary, location, description)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .db()?;
        for e in events {
            st.execute(params![
                source,
                e.user_id.to_string(),
                e.uid,
                fmt_ts(&e.start),
                fmt_ts(&e.end),
                e.all_day as i64,
                e.recurring as i64,
                e.summary,
                e.location,
                e.description
            ])
            .db()?;
        }
    }
    tx.commit().db()?;
    Ok(())
}

/// Events of a user's enabled sources overlapping `[from, to)`, by start.
pub fn events_between(
    c: &Connection,
    user: &UserId,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<CalendarEvent>> {
    let mut st = c
        .prepare(
            "SELECT e.* FROM calendar_events e JOIN calendar_sources s ON s.id = e.source_id
             WHERE e.user_id = ?1 AND s.enabled = 1 AND e.start_at < ?3
               AND (e.end_at > ?2 OR (e.end_at = e.start_at AND e.start_at >= ?2))
             ORDER BY e.start_at, e.summary",
        )
        .db()?;
    let rows = st
        .query_map(
            params![user.to_string(), fmt_ts(&from), fmt_ts(&to)],
            row_event,
        )
        .db()?;
    rows.collect::<rusqlite::Result<Vec<_>>>().db()
}

/// Events of everyone that ended in `[from, to)`, for follow-ups.
pub fn ended_between(
    c: &Connection,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<CalendarEvent>> {
    let mut st = c
        .prepare(
            "SELECT e.* FROM calendar_events e JOIN calendar_sources s ON s.id = e.source_id
             WHERE s.enabled = 1 AND e.end_at >= ?1 AND e.end_at < ?2 ORDER BY e.end_at",
        )
        .db()?;
    let rows = st
        .query_map(params![fmt_ts(&from), fmt_ts(&to)], row_event)
        .db()?;
    rows.collect::<rusqlite::Result<Vec<_>>>().db()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FollowUp {
    pub event_key: String,
    pub summary: String,
    pub ended_at: DateTime<Utc>,
    pub at: DateTime<Utc>,
}

/// Records that she will ask about an event. False when she already did.
pub fn add_followup(c: &Connection, user: &UserId, f: &FollowUp) -> Result<bool> {
    let n = c
        .execute(
            "INSERT OR IGNORE INTO calendar_followups (user_id, event_key, summary, ended_at, at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                user.to_string(),
                f.event_key,
                f.summary,
                fmt_ts(&f.ended_at),
                fmt_ts(&f.at)
            ],
        )
        .db()?;
    Ok(n == 1)
}

/// The follow-up she decided on most recently, if after `since`.
pub fn latest_followup(
    c: &Connection,
    user: &UserId,
    since: DateTime<Utc>,
) -> Result<Option<FollowUp>> {
    c.query_row(
        "SELECT event_key, summary, ended_at, at FROM calendar_followups
         WHERE user_id = ?1 AND at >= ?2 ORDER BY at DESC LIMIT 1",
        params![user.to_string(), fmt_ts(&since)],
        |r| {
            let e: String = r.get(2)?;
            let a: String = r.get(3)?;
            Ok(FollowUp {
                event_key: r.get(0)?,
                summary: r.get(1)?,
                ended_at: parse_ts(&e),
                at: parse_ts(&a),
            })
        },
    )
    .optional()
    .db()
}

/// Drops follow-up records older than `before`.
pub fn prune_followups(c: &Connection, before: DateTime<Utc>) -> Result<usize> {
    c.execute(
        "DELETE FROM calendar_followups WHERE at < ?1",
        [fmt_ts(&before)],
    )
    .db()
}

/// A link to her schedule for calendar apps. Only a hash of the token is kept.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Feed {
    pub id: String,
    #[serde(skip)]
    pub hash: String,
    pub user_id: UserId,
    pub created_at: DateTime<Utc>,
    pub last_fetch_at: Option<DateTime<Utc>>,
}

fn row_feed(r: &Row<'_>) -> rusqlite::Result<Feed> {
    let uid: String = r.get("user_id")?;
    let created: String = r.get("created_at")?;
    Ok(Feed {
        id: r.get("id")?,
        hash: r.get("hash")?,
        user_id: parse_id(&uid)?,
        created_at: parse_ts(&created),
        last_fetch_at: opt_ts(r.get("last_fetch_at")?),
    })
}

pub fn insert_feed(c: &Connection, f: &Feed) -> Result<()> {
    c.execute(
        "INSERT INTO calendar_feeds (id, hash, user_id, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![f.id, f.hash, f.user_id.to_string(), fmt_ts(&f.created_at)],
    )
    .db()?;
    Ok(())
}

pub fn list_feeds(c: &Connection, user: Option<&UserId>) -> Result<Vec<Feed>> {
    let mut st = c
        .prepare(
            "SELECT * FROM calendar_feeds WHERE ?1 IS NULL OR user_id = ?1 ORDER BY created_at",
        )
        .db()?;
    let rows = st.query_map([user.map(|u| u.to_string())], row_feed).db()?;
    rows.collect::<rusqlite::Result<Vec<_>>>().db()
}

pub fn get_feed(c: &Connection, id: &str) -> Result<Option<Feed>> {
    c.query_row("SELECT * FROM calendar_feeds WHERE id = ?1", [id], row_feed)
        .optional()
        .db()
}

/// The feed with this token hash, marking it fetched.
pub fn use_feed(c: &Connection, hash: &str, now: DateTime<Utc>) -> Result<Option<Feed>> {
    let f = c
        .query_row(
            "SELECT * FROM calendar_feeds WHERE hash = ?1",
            [hash],
            row_feed,
        )
        .optional()
        .db()?;
    if let Some(f) = &f {
        c.execute(
            "UPDATE calendar_feeds SET last_fetch_at = ?2 WHERE id = ?1",
            params![f.id, fmt_ts(&now)],
        )
        .db()?;
    }
    Ok(f)
}

pub fn delete_feed(c: &Connection, id: &str) -> Result<bool> {
    let n = c
        .execute("DELETE FROM calendar_feeds WHERE id = ?1", [id])
        .db()?;
    Ok(n == 1)
}
