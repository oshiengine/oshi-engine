//! Her activities (`oshi-life` plans them). One row each, with the parts and
//! the place as JSON in `data`, and the people who join (their contacts) in
//! their own table, so deleting a person takes them off without touching
//! the rest.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::ids::{ActivityId, ChatId, ContactId, UserId};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::util::{SqlResultExt, fmt_ts, parse_id, parse_ts};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivityRow {
    pub id: ActivityId,
    pub title: String,
    pub kind: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub status: String,
    /// `her`, `caught` or `admin`.
    pub decided_by: String,
    pub user_id: Option<UserId>,
    pub chat_id: Option<ChatId>,
    /// Steps, place and the rest, as the engine wrote them.
    pub data: serde_json::Value,
    /// People who join, with their name now.
    pub with: Vec<ActivityPerson>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Someone who joins: their contact, their user when they are one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActivityPerson {
    pub contact_id: ContactId,
    pub user_id: Option<UserId>,
    pub name: String,
}

/// Inserts or replaces one activity and who joins it.
pub fn save(c: &mut Connection, a: &ActivityRow) -> Result<()> {
    let tx = c.transaction().db()?;
    // Ids that are gone (a deleted person or chat) are dropped, not refused.
    let known_user = |u: &UserId| -> rusqlite::Result<bool> {
        tx.query_row("SELECT 1 FROM users WHERE id = ?1", [u.to_string()], |_| {
            Ok(())
        })
        .optional()
        .map(|r| r.is_some())
    };
    let user = match &a.user_id {
        Some(u) if known_user(u).db()? => Some(u.to_string()),
        _ => None,
    };
    let chat = match &a.chat_id {
        Some(ch) => tx
            .query_row(
                "SELECT 1 FROM chats WHERE id = ?1",
                [ch.to_string()],
                |_| Ok(()),
            )
            .optional()
            .db()?
            .map(|_| ch.to_string()),
        None => None,
    };
    tx.execute(
        "INSERT INTO activities (id, title, kind, start_at, end_at, status, decided_by, user_id, chat_id, data, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET title = excluded.title, kind = excluded.kind,
           start_at = excluded.start_at, end_at = excluded.end_at, status = excluded.status,
           decided_by = excluded.decided_by, user_id = excluded.user_id, chat_id = excluded.chat_id,
           data = excluded.data, updated_at = excluded.updated_at",
        params![
            a.id.to_string(),
            a.title,
            a.kind,
            fmt_ts(&a.start),
            fmt_ts(&a.end),
            a.status,
            a.decided_by,
            user,
            chat,
            a.data.to_string(),
            fmt_ts(&a.created_at),
            fmt_ts(&a.updated_at),
        ],
    )
    .db()?;
    tx.execute(
        "DELETE FROM activity_contacts WHERE activity_id = ?1",
        [a.id.to_string()],
    )
    .db()?;
    for p in &a.with {
        tx.execute(
            "INSERT OR IGNORE INTO activity_contacts (activity_id, contact_id)
             SELECT ?1, id FROM contacts WHERE id = ?2",
            params![a.id.to_string(), p.contact_id.to_string()],
        )
        .db()?;
    }
    tx.commit().db()?;
    Ok(())
}

pub fn get(c: &Connection, id: &ActivityId) -> Result<Option<ActivityRow>> {
    let rows = query(c, "WHERE a.id = ?1", &[&id.to_string()])?;
    Ok(rows.into_iter().next())
}

/// Activities that overlap `from..to`, by start.
pub fn between(c: &Connection, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Vec<ActivityRow>> {
    query(
        c,
        "WHERE a.end_at > ?1 AND a.start_at < ?2",
        &[&fmt_ts(&from), &fmt_ts(&to)],
    )
}

/// Activities that end after `t`, by start.
pub fn ending_after(c: &Connection, t: DateTime<Utc>) -> Result<Vec<ActivityRow>> {
    query(c, "WHERE a.end_at > ?1", &[&fmt_ts(&t)])
}

/// Drops activities that ended before `before`. Returns how many.
pub fn prune(c: &Connection, before: DateTime<Utc>) -> Result<usize> {
    c.execute(
        "DELETE FROM activities WHERE end_at < ?1",
        [fmt_ts(&before)],
    )
    .db()
}

fn query(c: &Connection, filter: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<ActivityRow>> {
    let sql = format!(
        "SELECT a.id, a.title, a.kind, a.start_at, a.end_at, a.status, a.decided_by, a.user_id, a.chat_id,
                a.data, a.created_at, a.updated_at,
                (SELECT json_group_array(json_array(p.contact_id, k.user_id, COALESCE(u.display_name, k.name)))
                   FROM activity_contacts p JOIN contacts k ON k.id = p.contact_id
                   LEFT JOIN users u ON u.id = k.user_id
                  WHERE p.activity_id = a.id) AS people
           FROM activities a {filter} ORDER BY a.start_at, a.id"
    );
    let mut st = c.prepare(&sql).db()?;
    st.query_map(args, |r| {
        let id: String = r.get(0)?;
        let user: Option<String> = r.get(7)?;
        let chat: Option<String> = r.get(8)?;
        let data: String = r.get(9)?;
        let people: Option<String> = r.get(12)?;
        let with: Vec<(String, Option<String>, String)> = people
            .and_then(|p| serde_json::from_str(&p).ok())
            .unwrap_or_default();
        Ok(ActivityRow {
            id: parse_id(&id)?,
            title: r.get(1)?,
            kind: r.get(2)?,
            start: parse_ts(&r.get::<_, String>(3)?),
            end: parse_ts(&r.get::<_, String>(4)?),
            status: r.get(5)?,
            decided_by: r.get(6)?,
            user_id: user.map(|u| parse_id(&u)).transpose()?,
            chat_id: chat.map(|c| parse_id(&c)).transpose()?,
            data: serde_json::from_str(&data).unwrap_or_default(),
            with: with
                .into_iter()
                .filter_map(|(k, u, name)| {
                    Some(ActivityPerson {
                        contact_id: k.parse().ok()?,
                        user_id: u.and_then(|u| u.parse().ok()),
                        name,
                    })
                })
                .collect(),
            created_at: parse_ts(&r.get::<_, String>(10)?),
            updated_at: parse_ts(&r.get::<_, String>(11)?),
        })
    })
    .db()?
    .collect::<rusqlite::Result<_>>()
    .db()
}

/// Drops the activities `user` joined. Her own events stay; the person
/// only leaves the guest list. Returns how many.
pub fn delete_joined_by(c: &Connection, user: &UserId) -> Result<usize> {
    c.execute(
        "DELETE FROM activities WHERE decided_by != 'event' AND id IN (
            SELECT p.activity_id FROM activity_contacts p JOIN contacts k ON k.id = p.contact_id
             WHERE k.user_id = ?1)",
        [user.to_string()],
    )
    .db()
}

/// Deletes one activity, with what hangs on it. True when it was there.
pub fn delete(c: &Connection, id: &ActivityId) -> Result<bool> {
    c.execute("DELETE FROM activities WHERE id = ?1", [id.to_string()])
        .db()
        .map(|n| n > 0)
}
