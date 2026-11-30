//! Invite codes for signing up from the web chat. Only a hash of the code
//! is stored.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::ids::{LoginId, UserId};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::util::{SqlResultExt, fmt_ts, opt_ts, parse_id, parse_ts};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Invite {
    pub id: String,
    #[serde(skip)]
    pub hash: String,
    /// The user the new login acts as; none creates a new user.
    pub user_id: Option<UserId>,
    /// Who it is for, as the admin wrote it.
    pub note: String,
    /// Key id of the admin who made it.
    pub created_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
    pub login_id: Option<LoginId>,
}

fn row_invite(r: &Row<'_>) -> rusqlite::Result<Invite> {
    let uid: Option<String> = r.get("user_id")?;
    let login: Option<String> = r.get("login_id")?;
    let created: String = r.get("created_at")?;
    let expires: String = r.get("expires_at")?;
    Ok(Invite {
        id: r.get("id")?,
        hash: r.get("hash")?,
        user_id: uid.map(|u| parse_id(&u)).transpose()?,
        note: r.get("note")?,
        created_by: r.get("created_by")?,
        created_at: parse_ts(&created),
        expires_at: parse_ts(&expires),
        used_at: opt_ts(r.get("used_at")?),
        login_id: login.map(|l| parse_id(&l)).transpose()?,
    })
}

pub fn insert(c: &Connection, i: &Invite) -> Result<()> {
    c.execute(
        "INSERT INTO invites (id, hash, user_id, note, created_by, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            i.id,
            i.hash,
            i.user_id.map(|u| u.to_string()),
            i.note,
            i.created_by,
            fmt_ts(&i.created_at),
            fmt_ts(&i.expires_at)
        ],
    )
    .db()?;
    Ok(())
}

/// Every invite, newest first.
pub fn list(c: &Connection) -> Result<Vec<Invite>> {
    let mut st = c
        .prepare("SELECT * FROM invites ORDER BY created_at DESC")
        .db()?;
    let rows = st.query_map([], row_invite).db()?;
    rows.collect::<rusqlite::Result<Vec<_>>>().db()
}

/// An unused invite with this code hash that has not expired at `now`.
pub fn open_by_hash(c: &Connection, hash: &str, now: DateTime<Utc>) -> Result<Option<Invite>> {
    c.query_row(
        "SELECT * FROM invites WHERE hash = ?1 AND used_at IS NULL AND expires_at > ?2",
        params![hash, fmt_ts(&now)],
        row_invite,
    )
    .optional()
    .db()
}

/// Marks an invite used by `login`. False when it was used meanwhile.
pub fn mark_used(c: &Connection, id: &str, login: &LoginId, now: DateTime<Utc>) -> Result<bool> {
    let n = c
        .execute(
            "UPDATE invites SET used_at = ?2, login_id = ?3 WHERE id = ?1 AND used_at IS NULL",
            params![id, fmt_ts(&now), login.to_string()],
        )
        .db()?;
    Ok(n == 1)
}

pub fn delete(c: &Connection, id: &str) -> Result<bool> {
    let n = c
        .execute("DELETE FROM invites WHERE id = ?1", params![id])
        .db()?;
    Ok(n == 1)
}
