//! Long memory rows. Every memory keeps the date and time it refers to and
//! the character's emotional state at that moment.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::emotion::EmotionState;
use oshi_core::ids::{ChatId, MemoryId, UserId};
use oshi_core::platform::Platform;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::util::{SqlResultExt, decode_vec, encode_vec, fmt_ts, opt_ts, parse_id, parse_ts};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// Something that happened: "We watched a movie together, he fell asleep."
    Episode,
    /// A stable fact: "His sister is called Anna."
    Fact,
    /// A like or dislike: "He hates mushrooms."
    Preference,
    /// A dated plan or event: "He has an exam on 3 December."
    Event,
    /// Summary of a whole conversation.
    Summary,
    /// Something she concluded about herself or the relationship.
    Reflection,
}

impl MemoryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryKind::Episode => "episode",
            MemoryKind::Fact => "fact",
            MemoryKind::Preference => "preference",
            MemoryKind::Event => "event",
            MemoryKind::Summary => "summary",
            MemoryKind::Reflection => "reflection",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "fact" => MemoryKind::Fact,
            "preference" => MemoryKind::Preference,
            "event" => MemoryKind::Event,
            "summary" => MemoryKind::Summary,
            "reflection" => MemoryKind::Reflection,
            _ => MemoryKind::Episode,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub id: MemoryId,
    /// `None` for memories about herself or the world.
    pub user_id: Option<UserId>,
    pub kind: MemoryKind,
    pub content: String,
    pub platform: Option<Platform>,
    pub chat_id: Option<ChatId>,
    /// When the remembered thing happened.
    pub created_at: DateTime<Utc>,
    /// Her emotional state at that time.
    pub emotion: EmotionState,
    /// `0.0..=1.0`, how much it matters to her.
    pub importance: f32,
    pub tags: Vec<String>,
    #[serde(skip)]
    pub embedding: Option<Vec<f32>>,
    pub embedding_model: Option<String>,
    pub recall_count: u32,
    pub last_recalled_at: Option<DateTime<Utc>>,
}

pub(crate) fn row_memory(r: &Row<'_>) -> rusqlite::Result<MemoryRecord> {
    let id: String = r.get("id")?;
    let uid: Option<String> = r.get("user_id")?;
    let chat: Option<String> = r.get("chat_id")?;
    let kind: String = r.get("kind")?;
    let platform: Option<String> = r.get("platform")?;
    let created: String = r.get("created_at")?;
    let emotion: String = r.get("emotion")?;
    let tags: String = r.get("tags")?;
    let emb: Option<Vec<u8>> = r.get("embedding")?;
    Ok(MemoryRecord {
        id: parse_id(&id)?,
        user_id: uid.map(|u| parse_id(&u)).transpose()?,
        kind: MemoryKind::parse(&kind),
        content: r.get("content")?,
        platform: platform.map(Platform::new),
        chat_id: chat.map(|c| parse_id(&c)).transpose()?,
        created_at: parse_ts(&created),
        emotion: serde_json::from_str(&emotion)
            .unwrap_or_else(|_| EmotionState::neutral(parse_ts(&created))),
        importance: r.get::<_, f64>("importance")? as f32,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        embedding: emb.map(|b| decode_vec(&b)),
        embedding_model: r.get("embedding_model")?,
        recall_count: r.get::<_, i64>("recall_count")? as u32,
        last_recalled_at: opt_ts(r.get("last_recalled_at")?),
    })
}

pub fn insert(c: &Connection, m: &MemoryRecord) -> Result<()> {
    c.execute(
        "INSERT INTO memories (id, user_id, kind, content, platform, chat_id, created_at, emotion,
            importance, tags, embedding, embedding_model)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            m.id.to_string(),
            m.user_id.map(|u| u.to_string()),
            m.kind.as_str(),
            m.content,
            m.platform.as_ref().map(|p| p.as_str().to_string()),
            m.chat_id.map(|c| c.to_string()),
            fmt_ts(&m.created_at),
            serde_json::to_string(&m.emotion)?,
            m.importance as f64,
            serde_json::to_string(&m.tags)?,
            m.embedding.as_deref().map(encode_vec),
            m.embedding_model
        ],
    )
    .db()?;
    Ok(())
}

pub fn get(c: &Connection, id: &MemoryId) -> Result<Option<MemoryRecord>> {
    c.query_row(
        "SELECT * FROM memories WHERE id = ?1",
        [id.to_string()],
        row_memory,
    )
    .optional()
    .db()
}

#[derive(Debug, Clone, Default)]
pub struct MemoryQuery {
    pub user_id: Option<UserId>,
    /// Include memories with no user (about herself) when filtering by user.
    pub include_global: bool,
    pub kind: Option<MemoryKind>,
    /// Plain substring filter.
    pub text: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

pub fn list(c: &Connection, q: &MemoryQuery) -> Result<Vec<MemoryRecord>> {
    let mut sql = String::from("SELECT * FROM memories WHERE 1=1");
    let mut args: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(u) = q.user_id {
        args.push(u.to_string().into());
        if q.include_global {
            sql.push_str(&format!(
                " AND (user_id = ?{} OR user_id IS NULL)",
                args.len()
            ));
        } else {
            sql.push_str(&format!(" AND user_id = ?{}", args.len()));
        }
    }
    if let Some(k) = q.kind {
        args.push(k.as_str().to_string().into());
        sql.push_str(&format!(" AND kind = ?{}", args.len()));
    }
    if let Some(t) = q.text.as_ref().filter(|t| !t.trim().is_empty()) {
        args.push(format!("%{}%", t.trim()).into());
        sql.push_str(&format!(" AND content LIKE ?{}", args.len()));
    }
    let limit = if q.limit == 0 { 50 } else { q.limit };
    sql.push_str(&format!(
        " ORDER BY created_at DESC LIMIT {limit} OFFSET {}",
        q.offset
    ));
    let mut st = c.prepare(&sql).db()?;
    st.query_map(rusqlite::params_from_iter(args), row_memory)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

/// Id, owner and vector of one embedded memory.
pub type EmbeddingRow = (MemoryId, Option<UserId>, Vec<f32>);

/// Every embedded memory, for building the in-memory index at startup.
pub fn all_embeddings(c: &Connection) -> Result<Vec<EmbeddingRow>> {
    let mut st = c
        .prepare("SELECT id, user_id, embedding FROM memories WHERE embedding IS NOT NULL")
        .db()?;
    st.query_map([], |r| {
        let id: String = r.get(0)?;
        let uid: Option<String> = r.get(1)?;
        let emb: Vec<u8> = r.get(2)?;
        Ok((
            parse_id(&id)?,
            uid.map(|u| parse_id(&u)).transpose()?,
            decode_vec(&emb),
        ))
    })
    .db()?
    .collect::<rusqlite::Result<_>>()
    .db()
}

/// Embedded memories whose vector belongs to `space` (see `embedding_model`).
pub fn embeddings_in_space(c: &Connection, space: &str) -> Result<Vec<EmbeddingRow>> {
    let mut st = c
        .prepare(
            "SELECT id, user_id, embedding FROM memories
             WHERE embedding IS NOT NULL AND embedding_model = ?1",
        )
        .db()?;
    st.query_map([space], |r| {
        let id: String = r.get(0)?;
        let uid: Option<String> = r.get(1)?;
        let emb: Vec<u8> = r.get(2)?;
        Ok((
            parse_id(&id)?,
            uid.map(|u| parse_id(&u)).transpose()?,
            decode_vec(&emb),
        ))
    })
    .db()?
    .collect::<rusqlite::Result<_>>()
    .db()
}

/// Memories with no vector, or a vector from another space than `space`.
pub fn needing_embedding(c: &Connection, space: &str, limit: usize) -> Result<Vec<MemoryRecord>> {
    let mut st = c
        .prepare(
            "SELECT * FROM memories
             WHERE embedding IS NULL OR embedding_model IS NULL OR embedding_model != ?1
             ORDER BY created_at DESC LIMIT ?2",
        )
        .db()?;
    st.query_map(params![space, limit as i64], row_memory)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

/// Memories without a vector, e.g. written while the embedder was down.
pub fn missing_embeddings(c: &Connection, limit: usize) -> Result<Vec<MemoryRecord>> {
    let mut st = c
        .prepare("SELECT * FROM memories WHERE embedding IS NULL ORDER BY created_at DESC LIMIT ?1")
        .db()?;
    st.query_map([limit as i64], row_memory)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

pub fn set_embedding(c: &Connection, id: &MemoryId, v: &[f32], model: &str) -> Result<()> {
    c.execute(
        "UPDATE memories SET embedding = ?2, embedding_model = ?3 WHERE id = ?1",
        params![id.to_string(), encode_vec(v), model],
    )
    .db()?;
    Ok(())
}

pub fn mark_recalled(c: &Connection, ids: &[MemoryId], now: DateTime<Utc>) -> Result<()> {
    let ts = fmt_ts(&now);
    for id in ids {
        c.execute(
            "UPDATE memories SET recall_count = recall_count + 1, last_recalled_at = ?2 WHERE id = ?1",
            params![id.to_string(), ts],
        )
        .db()?;
    }
    Ok(())
}

pub fn update_content(
    c: &Connection,
    id: &MemoryId,
    content: &str,
    importance: Option<f32>,
) -> Result<bool> {
    Ok(c.execute(
        "UPDATE memories SET content = ?2, importance = COALESCE(?3, importance), embedding = NULL WHERE id = ?1",
        params![id.to_string(), content, importance.map(|i| i as f64)],
    )
    .db()?
        > 0)
}

pub fn delete(c: &Connection, id: &MemoryId) -> Result<bool> {
    Ok(
        c.execute("DELETE FROM memories WHERE id = ?1", [id.to_string()])
            .db()?
            > 0,
    )
}

pub fn count(c: &Connection) -> Result<u64> {
    c.query_row("SELECT COUNT(*) FROM memories", [], |r| r.get::<_, i64>(0))
        .map(|n| n as u64)
        .db()
}
