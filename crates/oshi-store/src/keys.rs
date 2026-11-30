//! API key records. Only a hash of the secret is stored; see `oshi-auth`.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::ids::{ApiKeyId, LoginId, UserId};
use oshi_core::scope::{AccessLevel, Scope};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::util::{SqlResultExt, fmt_ts, opt_ts, parse_id, parse_ts};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeyRecord {
    pub id: ApiKeyId,
    pub name: String,
    /// Public lookup part of the key, safe to show.
    pub prefix: String,
    #[serde(skip_serializing)]
    pub hash: String,
    pub level: AccessLevel,
    pub scopes: Vec<Scope>,
    pub user_id: Option<UserId>,
    pub module_id: Option<String>,
    /// Set for session keys handed out by a username and password login.
    #[serde(default)]
    pub login_id: Option<LoginId>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

fn row_key(r: &Row<'_>) -> rusqlite::Result<ApiKeyRecord> {
    let id: String = r.get("id")?;
    let level: String = r.get("level")?;
    let scopes: String = r.get("scopes")?;
    let uid: Option<String> = r.get("user_id")?;
    let login: Option<String> = r.get("login_id")?;
    let created: String = r.get("created_at")?;
    Ok(ApiKeyRecord {
        id: parse_id(&id)?,
        name: r.get("name")?,
        prefix: r.get("prefix")?,
        hash: r.get("hash")?,
        level: level.parse().unwrap_or(AccessLevel::Viewer),
        scopes: serde_json::from_str(&scopes).unwrap_or_default(),
        user_id: uid.map(|u| parse_id(&u)).transpose()?,
        module_id: r.get("module_id")?,
        login_id: login.map(|l| parse_id(&l)).transpose()?,
        created_at: parse_ts(&created),
        last_used_at: opt_ts(r.get("last_used_at")?),
        expires_at: opt_ts(r.get("expires_at")?),
        revoked_at: opt_ts(r.get("revoked_at")?),
    })
}

pub fn insert(c: &Connection, k: &ApiKeyRecord) -> Result<()> {
    c.execute(
        "INSERT INTO api_keys (id, name, prefix, hash, level, scopes, user_id, module_id, created_at, expires_at, login_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            k.id.to_string(),
            k.name,
            k.prefix,
            k.hash,
            k.level.as_str(),
            serde_json::to_string(&k.scopes)?,
            k.user_id.map(|u| u.to_string()),
            k.module_id,
            fmt_ts(&k.created_at),
            k.expires_at.as_ref().map(fmt_ts),
            k.login_id.map(|l| l.to_string())
        ],
    )
    .db()?;
    Ok(())
}

pub fn by_prefix(c: &Connection, prefix: &str) -> Result<Option<ApiKeyRecord>> {
    c.query_row(
        "SELECT * FROM api_keys WHERE prefix = ?1",
        [prefix],
        row_key,
    )
    .optional()
    .db()
}

pub fn get(c: &Connection, id: &ApiKeyId) -> Result<Option<ApiKeyRecord>> {
    c.query_row(
        "SELECT * FROM api_keys WHERE id = ?1",
        [id.to_string()],
        row_key,
    )
    .optional()
    .db()
}

pub fn list(c: &Connection) -> Result<Vec<ApiKeyRecord>> {
    let mut st = c
        .prepare("SELECT * FROM api_keys ORDER BY created_at")
        .db()?;
    st.query_map([], row_key)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

/// Active keys bound to a module, used when the supervisor (re)starts it.
pub fn for_module(c: &Connection, module_id: &str) -> Result<Vec<ApiKeyRecord>> {
    let mut st = c
        .prepare("SELECT * FROM api_keys WHERE module_id = ?1 AND revoked_at IS NULL")
        .db()?;
    st.query_map([module_id], row_key)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

pub fn touch(c: &Connection, id: &ApiKeyId, now: DateTime<Utc>) -> Result<()> {
    c.execute(
        "UPDATE api_keys SET last_used_at = ?2 WHERE id = ?1",
        params![id.to_string(), fmt_ts(&now)],
    )
    .db()?;
    Ok(())
}

pub fn revoke(c: &Connection, id: &ApiKeyId, now: DateTime<Utc>) -> Result<bool> {
    Ok(c.execute(
        "UPDATE api_keys SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL",
        params![id.to_string(), fmt_ts(&now)],
    )
    .db()?
        > 0)
}

/// Revokes the open sessions of a login, except `keep`. Returns how many.
pub fn revoke_for_login(
    c: &Connection,
    login: &LoginId,
    keep: Option<&ApiKeyId>,
    now: DateTime<Utc>,
) -> Result<usize> {
    c.execute(
        "UPDATE api_keys SET revoked_at = ?3
         WHERE login_id = ?1 AND revoked_at IS NULL AND (?2 IS NULL OR id != ?2)",
        params![login.to_string(), keep.map(|k| k.to_string()), fmt_ts(&now)],
    )
    .db()
}

/// Deletes the sessions of a login that are revoked or expired.
pub fn prune_for_login(c: &Connection, login: &LoginId, now: DateTime<Utc>) -> Result<usize> {
    c.execute(
        "DELETE FROM api_keys WHERE login_id = ?1
         AND (revoked_at IS NOT NULL OR (expires_at IS NOT NULL AND expires_at <= ?2))",
        params![login.to_string(), fmt_ts(&now)],
    )
    .db()
}
