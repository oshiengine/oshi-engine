//! Watcher incidents, kept for the settings UI and `oshi status`.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::ids::{ChatId, IncidentId};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::util::{SqlResultExt, fmt_ts, parse_id, parse_ts};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncidentRow {
    pub id: IncidentId,
    pub kind: String,
    pub detail: String,
    pub chat_id: Option<ChatId>,
    pub created_at: DateTime<Utc>,
}

pub fn insert(
    c: &Connection,
    kind: &str,
    detail: &str,
    chat: Option<ChatId>,
    now: DateTime<Utc>,
) -> Result<()> {
    c.execute(
        "INSERT INTO incidents (id, kind, detail, chat_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            IncidentId::new().to_string(),
            kind,
            detail,
            chat.map(|c| c.to_string()),
            fmt_ts(&now)
        ],
    )
    .db()?;
    Ok(())
}

pub fn recent(c: &Connection, limit: usize) -> Result<Vec<IncidentRow>> {
    let mut st = c
        .prepare("SELECT * FROM incidents ORDER BY created_at DESC LIMIT ?1")
        .db()?;
    st.query_map([limit as i64], |r| {
        let id: String = r.get("id")?;
        let chat: Option<String> = r.get("chat_id")?;
        let created: String = r.get("created_at")?;
        Ok(IncidentRow {
            id: parse_id(&id)?,
            kind: r.get("kind")?,
            detail: r.get("detail")?,
            chat_id: chat.map(|c| parse_id(&c)).transpose()?,
            created_at: parse_ts(&created),
        })
    })
    .db()?
    .collect::<rusqlite::Result<_>>()
    .db()
}

/// Drops incidents older than `before`.
pub fn prune(c: &Connection, before: DateTime<Utc>) -> Result<usize> {
    c.execute(
        "DELETE FROM incidents WHERE created_at < ?1",
        [fmt_ts(&before)],
    )
    .db()
}
