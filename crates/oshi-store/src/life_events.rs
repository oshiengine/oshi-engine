//! Her own events. Each one is an activity (`decided_by = 'event'`); this
//! table keeps what an activity has not: the kind, a note on what it is,
//! what happened there, and when she talked about it. The people she
//! invites have their own table with their answers, so deleting a contact
//! takes them off the list and leaves the event.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::ids::{ActivityId, ChatId, ContactId, UserId};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::util::{SqlResultExt, fmt_ts, opt_ts, parse_id, parse_ts};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LifeEventRow {
    pub activity_id: ActivityId,
    pub kind: String,
    pub note: String,
    /// `roll` (her day's roll) or `owner` (planned on request).
    pub origin: String,
    /// The day whose roll made it, `YYYY-MM-DD`.
    pub roll_date: Option<String>,
    /// What happened there, in her words, once it is over.
    pub outcome: Option<String>,
    /// When the outcome was asked for.
    pub outcome_at: Option<DateTime<Utc>>,
    /// Who she talked to about it before, and when.
    pub before_user: Option<UserId>,
    pub before_at: Option<DateTime<Utc>>,
    /// Who she told how it went, and when.
    pub after_user: Option<UserId>,
    pub after_at: Option<DateTime<Utc>>,
    pub guests: Vec<GuestRow>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Someone she invites.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuestRow {
    pub contact_id: ContactId,
    /// Read from the contact.
    pub user_id: Option<UserId>,
    /// Read from the contact, or the user's name.
    pub name: String,
    /// `pending`, `invited`, `yes`, `no`, `maybe`, `no_answer` or `unsent`.
    pub status: String,
    /// When an invite to a user was queued last.
    pub queued_at: Option<DateTime<Utc>>,
    pub invited_at: Option<DateTime<Utc>>,
    pub platform: Option<String>,
    pub chat_id: Option<ChatId>,
    pub answered_at: Option<DateTime<Utc>>,
}

fn exists(c: &Connection, table: &str, id: &str) -> rusqlite::Result<bool> {
    c.query_row(
        &format!("SELECT 1 FROM {table} WHERE id = ?1"),
        [id],
        |_| Ok(()),
    )
    .optional()
    .map(|r| r.is_some())
}

/// Inserts or replaces an event and its guests. The activity must exist.
/// Users, chats and contacts that are gone are dropped, not refused.
pub fn save(c: &mut Connection, e: &LifeEventRow) -> Result<()> {
    let tx = c.transaction().db()?;
    let user = |u: &Option<UserId>| -> rusqlite::Result<Option<String>> {
        match u {
            Some(u) if exists(&tx, "users", &u.to_string())? => Ok(Some(u.to_string())),
            _ => Ok(None),
        }
    };
    let before = user(&e.before_user).db()?;
    let after = user(&e.after_user).db()?;
    tx.execute(
        "INSERT INTO life_events (activity_id, kind, note, origin, roll_date, outcome, outcome_at,
                                  before_user, before_at, after_user, after_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(activity_id) DO UPDATE SET kind = excluded.kind, note = excluded.note,
           origin = excluded.origin, roll_date = excluded.roll_date, outcome = excluded.outcome,
           outcome_at = excluded.outcome_at, before_user = excluded.before_user,
           before_at = excluded.before_at, after_user = excluded.after_user,
           after_at = excluded.after_at, updated_at = excluded.updated_at",
        params![
            e.activity_id.to_string(),
            e.kind,
            e.note,
            e.origin,
            e.roll_date,
            e.outcome,
            e.outcome_at.as_ref().map(fmt_ts),
            before,
            e.before_at.as_ref().map(fmt_ts),
            after,
            e.after_at.as_ref().map(fmt_ts),
            fmt_ts(&e.created_at),
            fmt_ts(&e.updated_at),
        ],
    )
    .db()?;
    tx.execute(
        "DELETE FROM life_event_guests WHERE activity_id = ?1",
        [e.activity_id.to_string()],
    )
    .db()?;
    for g in &e.guests {
        let chat = match &g.chat_id {
            Some(ch) if exists(&tx, "chats", &ch.to_string()).db()? => Some(ch.to_string()),
            _ => None,
        };
        tx.execute(
            "INSERT OR IGNORE INTO life_event_guests
               (activity_id, contact_id, status, queued_at, invited_at, platform, chat_id, answered_at)
             SELECT ?1, id, ?3, ?4, ?5, ?6, ?7, ?8 FROM contacts WHERE id = ?2",
            params![
                e.activity_id.to_string(),
                g.contact_id.to_string(),
                g.status,
                g.queued_at.as_ref().map(fmt_ts),
                g.invited_at.as_ref().map(fmt_ts),
                g.platform,
                chat,
                g.answered_at.as_ref().map(fmt_ts),
            ],
        )
        .db()?;
    }
    tx.commit().db()?;
    Ok(())
}

pub fn get(c: &Connection, id: &ActivityId) -> Result<Option<LifeEventRow>> {
    Ok(query(c, "WHERE e.activity_id = ?1", &[&id.to_string()])?
        .into_iter()
        .next())
}

/// Every event, oldest first. They are few: a handful a week, and they go
/// with their activity.
pub fn all(c: &Connection) -> Result<Vec<LifeEventRow>> {
    query(c, "", &[])
}

/// Events made after `t`.
pub fn created_since(c: &Connection, t: DateTime<Utc>) -> Result<usize> {
    c.query_row(
        "SELECT COUNT(*) FROM life_events WHERE created_at > ?1",
        [fmt_ts(&t)],
        |r| r.get::<_, i64>(0),
    )
    .db()
    .map(|n| n as usize)
}

fn query(c: &Connection, filter: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<LifeEventRow>> {
    let sql = format!(
        "SELECT e.activity_id, e.kind, e.note, e.origin, e.roll_date, e.outcome, e.outcome_at,
                e.before_user, e.before_at, e.after_user, e.after_at, e.created_at, e.updated_at,
                (SELECT json_group_array(json_array(g.contact_id, k.user_id, COALESCE(u.display_name, k.name),
                         g.status, g.queued_at, g.invited_at, g.platform, g.chat_id, g.answered_at))
                   FROM life_event_guests g JOIN contacts k ON k.id = g.contact_id
                   LEFT JOIN users u ON u.id = k.user_id
                  WHERE g.activity_id = e.activity_id) AS guests
           FROM life_events e {filter} ORDER BY e.created_at, e.activity_id"
    );
    type Raw = (
        String,
        Option<String>,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let mut st = c.prepare(&sql).db()?;
    st.query_map(args, |r| {
        let id: String = r.get(0)?;
        let before: Option<String> = r.get(7)?;
        let after: Option<String> = r.get(9)?;
        let guests: Option<String> = r.get(13)?;
        let raw: Vec<Raw> = guests
            .and_then(|g| serde_json::from_str(&g).ok())
            .unwrap_or_default();
        Ok(LifeEventRow {
            activity_id: parse_id(&id)?,
            kind: r.get(1)?,
            note: r.get(2)?,
            origin: r.get(3)?,
            roll_date: r.get(4)?,
            outcome: r.get(5)?,
            outcome_at: opt_ts(r.get(6)?),
            before_user: before.map(|u| parse_id(&u)).transpose()?,
            before_at: opt_ts(r.get(8)?),
            after_user: after.map(|u| parse_id(&u)).transpose()?,
            after_at: opt_ts(r.get(10)?),
            created_at: parse_ts(&r.get::<_, String>(11)?),
            updated_at: parse_ts(&r.get::<_, String>(12)?),
            guests: raw
                .into_iter()
                .filter_map(|(k, u, name, status, q, i, p, ch, a)| {
                    Some(GuestRow {
                        contact_id: k.parse().ok()?,
                        user_id: u.and_then(|u| u.parse().ok()),
                        name,
                        status,
                        queued_at: opt_ts(q),
                        invited_at: opt_ts(i),
                        platform: p,
                        chat_id: ch.and_then(|c| c.parse().ok()),
                        answered_at: opt_ts(a),
                    })
                })
                .collect(),
        })
    })
    .db()?
    .collect::<rusqlite::Result<_>>()
    .db()
}
