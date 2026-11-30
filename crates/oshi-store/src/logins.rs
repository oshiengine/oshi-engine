//! Username and password logins for the web UI. Only an argon2id hash of
//! the password is stored; see `oshi-auth`.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::ids::{LoginId, UserId};
use oshi_core::scope::AccessLevel;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::util::{SqlResultExt, fmt_ts, opt_ts, parse_id, parse_ts};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginRecord {
    pub id: LoginId,
    /// Unique without regard to ASCII case.
    pub username: String,
    #[serde(skip_serializing, default)]
    pub password_hash: String,
    /// The user a session acts as.
    pub user_id: Option<UserId>,
    pub level: AccessLevel,
    pub created_at: DateTime<Utc>,
    pub last_login_at: Option<DateTime<Utc>>,
    pub disabled: bool,
}

fn row_login(r: &Row<'_>) -> rusqlite::Result<LoginRecord> {
    let id: String = r.get("id")?;
    let uid: Option<String> = r.get("user_id")?;
    let level: String = r.get("level")?;
    let created: String = r.get("created_at")?;
    Ok(LoginRecord {
        id: parse_id(&id)?,
        username: r.get("username")?,
        password_hash: r.get("password_hash")?,
        user_id: uid.map(|u| parse_id(&u)).transpose()?,
        level: level.parse().unwrap_or(AccessLevel::Viewer),
        created_at: parse_ts(&created),
        last_login_at: opt_ts(r.get("last_login_at")?),
        disabled: r.get::<_, i64>("disabled")? != 0,
    })
}

pub fn insert(c: &Connection, l: &LoginRecord) -> Result<()> {
    c.execute(
        "INSERT INTO logins (id, username, password_hash, user_id, level, created_at, last_login_at, disabled)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            l.id.to_string(),
            l.username,
            l.password_hash,
            l.user_id.map(|u| u.to_string()),
            l.level.as_str(),
            fmt_ts(&l.created_at),
            l.last_login_at.as_ref().map(fmt_ts),
            l.disabled as i64
        ],
    )
    .db()?;
    Ok(())
}

pub fn get(c: &Connection, id: &LoginId) -> Result<Option<LoginRecord>> {
    c.query_row(
        "SELECT * FROM logins WHERE id = ?1",
        [id.to_string()],
        row_login,
    )
    .optional()
    .db()
}

/// Looks a login up without regard to ASCII case.
pub fn by_username(c: &Connection, username: &str) -> Result<Option<LoginRecord>> {
    c.query_row(
        "SELECT * FROM logins WHERE username = ?1",
        [username.trim()],
        row_login,
    )
    .optional()
    .db()
}

pub fn list(c: &Connection) -> Result<Vec<LoginRecord>> {
    let mut st = c.prepare("SELECT * FROM logins ORDER BY created_at").db()?;
    st.query_map([], row_login)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

pub fn count(c: &Connection) -> Result<u64> {
    c.query_row("SELECT COUNT(*) FROM logins", [], |r| r.get::<_, i64>(0))
        .db()
        .map(|n| n.max(0) as u64)
}

/// Whether any login acts as `user`.
pub fn has_login(c: &Connection, user: &UserId) -> Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM logins WHERE user_id = ?1)",
        [user.to_string()],
        |r| r.get::<_, bool>(0),
    )
    .db()
}

/// Writes password hash, user, level and the disabled flag.
pub fn update(c: &Connection, l: &LoginRecord) -> Result<()> {
    let n = c
        .execute(
            "UPDATE logins SET password_hash = ?2, user_id = ?3, level = ?4, disabled = ?5
             WHERE id = ?1",
            params![
                l.id.to_string(),
                l.password_hash,
                l.user_id.map(|u| u.to_string()),
                l.level.as_str(),
                l.disabled as i64
            ],
        )
        .db()?;
    if n == 0 {
        return Err(oshi_core::Error::not_found(format!("login {}", l.id)));
    }
    Ok(())
}

pub fn touch(c: &Connection, id: &LoginId, now: DateTime<Utc>) -> Result<()> {
    c.execute(
        "UPDATE logins SET last_login_at = ?2 WHERE id = ?1",
        params![id.to_string(), fmt_ts(&now)],
    )
    .db()?;
    Ok(())
}

/// Deletes a login. Its session keys go with it.
pub fn delete(c: &Connection, id: &LoginId) -> Result<bool> {
    Ok(
        c.execute("DELETE FROM logins WHERE id = ?1", [id.to_string()])
            .db()?
            > 0,
    )
}
