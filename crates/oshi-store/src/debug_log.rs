//! The debug log of debug mode (`logging.debug`). It lives in a database
//! file of its own (`logs/debug.db`): a large log never grows `oshi.db`,
//! its backups or its lock, and removing old entries gives the space back.
//!
//! Entries arrive already masked. Each one about a person or a chat
//! carries their ids, so they can be removed with them.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use oshi_core::debug::DebugEntry;
use oshi_core::ids::{ChatId, UserId};
use oshi_core::{Error, Result};
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};
use serde::Serialize;

use crate::util::{SqlResultExt, fmt_ts, parse_ts};

const STEPS: &[&str] = &[r#"
CREATE TABLE debug_entries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    kind TEXT NOT NULL,
    user_id TEXT,
    chat_id TEXT,
    summary TEXT NOT NULL,
    body TEXT NOT NULL,
    bytes INTEGER NOT NULL
);
CREATE INDEX debug_at ON debug_entries(at);
CREATE INDEX debug_kind ON debug_entries(kind, id);
CREATE INDEX debug_user ON debug_entries(user_id) WHERE user_id IS NOT NULL;
CREATE INDEX debug_chat ON debug_entries(chat_id) WHERE chat_id IS NOT NULL;
"#];

/// The debug database. Cheap to clone.
#[derive(Clone)]
pub struct DebugDb {
    conn: Arc<Mutex<Connection>>,
    path: PathBuf,
}

impl DebugDb {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut conn = Connection::open(path).db()?;
        oshi_core::paths::make_private(path, false)?;
        // Before the first table, so deleted entries give their pages back.
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")
            .db()?;
        conn.pragma_update(None, "journal_mode", "WAL").db()?;
        conn.pragma_update(None, "synchronous", "NORMAL").db()?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).db()?;
        let current: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .db()?;
        for (i, sql) in STEPS.iter().enumerate() {
            let v = i as i64 + 1;
            if v <= current {
                continue;
            }
            let tx = conn.transaction().db()?;
            tx.execute_batch(sql).db()?;
            tx.pragma_update(None, "user_version", v).db()?;
            tx.commit().db()?;
        }
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: path.to_path_buf(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Runs `f` on the connection on the blocking pool.
    pub async fn call<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.call_blocking(f))
            .await
            .map_err(|e| Error::internal(format!("debug log task failed: {e}")))?
    }

    /// Runs `f` on the connection here. For the writer thread.
    pub fn call_blocking<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Connection) -> Result<T>,
    {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| Error::internal("debug log mutex poisoned"))?;
        f(&mut guard)
    }

    /// Bytes on disk: the database and its write-ahead log.
    pub fn file_bytes(&self) -> u64 {
        let mut total = 0;
        for ext in ["", "-wal"] {
            let mut p = self.path.as_os_str().to_owned();
            p.push(ext);
            total += std::fs::metadata(PathBuf::from(p))
                .map(|m| m.len())
                .unwrap_or(0);
        }
        total
    }
}

/// Stores entries in one transaction and sets their ids.
pub fn insert_all(c: &mut Connection, entries: &mut [DebugEntry]) -> Result<()> {
    let tx = c.transaction().db()?;
    {
        let mut st = tx
            .prepare_cached(
                "INSERT INTO debug_entries (at, kind, user_id, chat_id, summary, body, bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .db()?;
        for e in entries.iter_mut() {
            let body = e.body.to_string();
            let bytes = (body.len() + e.summary.len() + 64) as i64;
            st.execute(params![
                fmt_ts(&e.at),
                e.kind,
                e.user_id.map(|u| u.to_string()),
                e.chat_id.map(|c| c.to_string()),
                e.summary,
                body,
                bytes
            ])
            .db()?;
            e.id = tx.last_insert_rowid();
        }
    }
    tx.commit().db()
}

/// Largest page of debug entries.
pub const DEBUG_PAGE: usize = 1000;

/// What to list. Filters left empty match everything.
#[derive(Debug, Clone, Default)]
pub struct DebugQuery {
    /// A group (`llm`) or a whole kind (`llm.request`). Several allowed.
    pub kinds: Vec<String>,
    pub user: Option<UserId>,
    pub chat: Option<ChatId>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    /// Text in the summary or the body.
    pub q: Option<String>,
    /// Older than this id (paging back).
    pub before: Option<i64>,
    /// Newer than this id (new entries while watching).
    pub after: Option<i64>,
    /// At most [`DEBUG_PAGE`] and one more, which tells there are more.
    pub limit: usize,
}

fn where_clause(q: &DebugQuery) -> (String, Vec<SqlValue>) {
    let mut parts: Vec<String> = Vec::new();
    let mut args: Vec<SqlValue> = Vec::new();
    if !q.kinds.is_empty() {
        let mut or = Vec::new();
        for k in &q.kinds {
            if k.contains('.') {
                or.push("kind = ?".to_string());
                args.push(SqlValue::Text(k.clone()));
            } else {
                or.push("kind LIKE ? ESCAPE '\\'".to_string());
                args.push(SqlValue::Text(format!("{}.%", escape_like(k))));
            }
        }
        parts.push(format!("({})", or.join(" OR ")));
    }
    if let Some(u) = q.user {
        parts.push("user_id = ?".into());
        args.push(SqlValue::Text(u.to_string()));
    }
    if let Some(c) = q.chat {
        parts.push("chat_id = ?".into());
        args.push(SqlValue::Text(c.to_string()));
    }
    if let Some(t) = q.from {
        parts.push("at >= ?".into());
        args.push(SqlValue::Text(fmt_ts(&t)));
    }
    if let Some(t) = q.to {
        parts.push("at < ?".into());
        args.push(SqlValue::Text(fmt_ts(&t)));
    }
    if let Some(text) = q.q.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        parts.push("(summary LIKE ? ESCAPE '\\' OR body LIKE ? ESCAPE '\\')".into());
        let pat = SqlValue::Text(format!("%{}%", escape_like(text)));
        args.push(pat.clone());
        args.push(pat);
    }
    if let Some(id) = q.before {
        parts.push("id < ?".into());
        args.push(SqlValue::Integer(id));
    }
    if let Some(id) = q.after {
        parts.push("id > ?".into());
        args.push(SqlValue::Integer(id));
    }
    let clause = if parts.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", parts.join(" AND "))
    };
    (clause, args)
}

/// `%`, `_` and `\` taken literally in a LIKE pattern.
pub(crate) fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn row_entry(r: &Row<'_>, with_body: bool) -> rusqlite::Result<DebugEntry> {
    let at: String = r.get("at")?;
    let user: Option<String> = r.get("user_id")?;
    let chat: Option<String> = r.get("chat_id")?;
    let body = if with_body {
        let b: String = r.get("body")?;
        serde_json::from_str(&b).unwrap_or(serde_json::Value::String(b))
    } else {
        serde_json::Value::Null
    };
    Ok(DebugEntry {
        id: r.get("id")?,
        at: parse_ts(&at),
        kind: r.get("kind")?,
        user_id: user.and_then(|u| u.parse().ok()),
        chat_id: chat.and_then(|c| c.parse().ok()),
        summary: r.get("summary")?,
        body,
    })
}

/// Entries newest first without their bodies, with the size of each.
pub fn list(c: &Connection, q: &DebugQuery) -> Result<Vec<(DebugEntry, i64)>> {
    let (clause, args) = where_clause(q);
    // Watching for new ones reads forward, so a burst is not cut at the top.
    let order = if q.after.is_some() && q.before.is_none() {
        "ASC"
    } else {
        "DESC"
    };
    let sql = format!(
        "SELECT id, at, kind, user_id, chat_id, summary, bytes FROM debug_entries {clause}
         ORDER BY id {order} LIMIT {}",
        q.limit.clamp(1, DEBUG_PAGE + 1)
    );
    let mut st = c.prepare(&sql).db()?;
    let mut rows: Vec<(DebugEntry, i64)> = st
        .query_map(params_from_iter(args), |r| {
            Ok((row_entry(r, false)?, r.get("bytes")?))
        })
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()?;
    if order == "ASC" {
        rows.reverse();
    }
    Ok(rows)
}

/// How many entries match, by kind group.
pub fn group_counts(c: &Connection, q: &DebugQuery) -> Result<Vec<(String, i64)>> {
    let mut q = q.clone();
    q.kinds.clear();
    q.before = None;
    q.after = None;
    let (clause, args) = where_clause(&q);
    let sql = format!(
        "SELECT substr(kind, 1, instr(kind || '.', '.') - 1) AS g, COUNT(*) FROM debug_entries {clause}
         GROUP BY g ORDER BY g"
    );
    let mut st = c.prepare(&sql).db()?;
    st.query_map(params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?)))
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

pub fn get(c: &Connection, id: i64) -> Result<Option<DebugEntry>> {
    c.query_row("SELECT * FROM debug_entries WHERE id = ?1", [id], |r| {
        row_entry(r, true)
    })
    .optional()
    .db()
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DebugStats {
    pub entries: i64,
    /// Bytes of the stored entries, what the size cap counts.
    pub bytes: i64,
    pub oldest: Option<DateTime<Utc>>,
    pub newest: Option<DateTime<Utc>>,
}

pub fn stats(c: &Connection) -> Result<DebugStats> {
    c.query_row(
        "SELECT COUNT(*), COALESCE(SUM(bytes), 0), MIN(at), MAX(at) FROM debug_entries",
        [],
        |r| {
            let oldest: Option<String> = r.get(2)?;
            let newest: Option<String> = r.get(3)?;
            Ok(DebugStats {
                entries: r.get(0)?,
                bytes: r.get(1)?,
                oldest: oldest.map(|s| parse_ts(&s)),
                newest: newest.map(|s| parse_ts(&s)),
            })
        },
    )
    .db()
}

/// Gives the pages of deleted rows back to the file system.
fn shrink(c: &Connection) {
    let _ = c.execute_batch("PRAGMA incremental_vacuum;");
}

/// Removes every entry.
pub fn clear(c: &Connection) -> Result<usize> {
    let n = c.execute("DELETE FROM debug_entries", []).db()?;
    shrink(c);
    Ok(n)
}

/// Removes the entries about these people and chats.
pub fn purge(c: &Connection, users: &[UserId], chats: &[ChatId]) -> Result<usize> {
    let mut n = 0;
    for u in users {
        n += c
            .execute(
                "DELETE FROM debug_entries WHERE user_id = ?1",
                [u.to_string()],
            )
            .db()?;
    }
    for ch in chats {
        n += c
            .execute(
                "DELETE FROM debug_entries WHERE chat_id = ?1",
                [ch.to_string()],
            )
            .db()?;
    }
    if n > 0 {
        shrink(c);
    }
    Ok(n)
}

/// Removes entries older than `before`, and the oldest ones while the
/// entries take more than `max_bytes` (down to nine tenths of it).
pub fn prune(c: &Connection, before: DateTime<Utc>, max_bytes: i64) -> Result<usize> {
    let mut n = c
        .execute("DELETE FROM debug_entries WHERE at < ?1", [fmt_ts(&before)])
        .db()?;
    let total: i64 = c
        .query_row(
            "SELECT COALESCE(SUM(bytes), 0) FROM debug_entries",
            [],
            |r| r.get(0),
        )
        .db()?;
    if total > max_bytes {
        let keep = max_bytes / 10 * 9;
        let cut: Option<i64> = c
            .query_row(
                "SELECT id FROM (SELECT id, SUM(bytes) OVER (ORDER BY id DESC) AS run
                   FROM debug_entries) WHERE run > ?1 ORDER BY id DESC LIMIT 1",
                [keep],
                |r| r.get(0),
            )
            .optional()
            .db()?;
        if let Some(id) = cut {
            n += c
                .execute("DELETE FROM debug_entries WHERE id <= ?1", [id])
                .db()?;
        }
    }
    if n > 0 {
        shrink(c);
    }
    Ok(n)
}
