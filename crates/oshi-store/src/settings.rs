//! Small key/value store for runtime state that must survive restarts
//! (current emotion, last initiative times, correction stats, ...).

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::emotion::EmotionState;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::util::{SqlResultExt, fmt_ts, parse_ts};

pub fn get_raw(c: &Connection, key: &str) -> Result<Option<String>> {
    c.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .optional()
    .db()
}

pub fn get<T: DeserializeOwned>(c: &Connection, key: &str) -> Result<Option<T>> {
    match get_raw(c, key)? {
        Some(v) => Ok(serde_json::from_str(&v).ok()),
        None => Ok(None),
    }
}

pub fn set<T: Serialize>(c: &Connection, key: &str, value: &T, now: DateTime<Utc>) -> Result<()> {
    c.execute(
        "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![key, serde_json::to_string(value)?, fmt_ts(&now)],
    )
    .db()?;
    Ok(())
}

pub fn delete(c: &Connection, key: &str) -> Result<()> {
    c.execute("DELETE FROM settings WHERE key = ?1", [key])
        .db()?;
    Ok(())
}

/// Keys starting with `prefix`, with their JSON values.
pub fn list_prefix(c: &Connection, prefix: &str) -> Result<Vec<(String, serde_json::Value)>> {
    let mut st = c
        .prepare("SELECT key, value FROM settings WHERE key LIKE ?1 ORDER BY key")
        .db()?;
    st.query_map([format!("{prefix}%")], |r| {
        let v: String = r.get(1)?;
        Ok((
            r.get(0)?,
            serde_json::from_str(&v).unwrap_or(serde_json::Value::Null),
        ))
    })
    .db()?
    .collect::<rusqlite::Result<_>>()
    .db()
}

pub fn log_emotion(c: &Connection, state: &EmotionState) -> Result<()> {
    c.execute(
        "INSERT INTO emotion_log (at, state) VALUES (?1, ?2)",
        params![fmt_ts(&state.updated_at), serde_json::to_string(state)?],
    )
    .db()?;
    Ok(())
}

/// Emotion history since `since`, oldest first.
pub fn emotion_history(
    c: &Connection,
    since: DateTime<Utc>,
    limit: usize,
) -> Result<Vec<EmotionState>> {
    let mut st = c
        .prepare("SELECT at, state FROM emotion_log WHERE at >= ?1 ORDER BY at LIMIT ?2")
        .db()?;
    st.query_map(params![fmt_ts(&since), limit as i64], |r| {
        let at: String = r.get(0)?;
        let s: String = r.get(1)?;
        let at = parse_ts(&at);
        let mut state: EmotionState =
            serde_json::from_str(&s).unwrap_or_else(|_| EmotionState::neutral(at));
        state.updated_at = at;
        Ok(state)
    })
    .db()?
    .collect::<rusqlite::Result<_>>()
    .db()
}

/// Drops emotion history older than `before`. Memories keep their own copy.
pub fn prune_emotion_log(c: &Connection, before: DateTime<Utc>) -> Result<usize> {
    c.execute("DELETE FROM emotion_log WHERE at < ?1", [fmt_ts(&before)])
        .db()
}
