//! Chats, the message log and conversation sessions.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::ids::{ChatId, MessageId, SessionId, UserId};
use oshi_core::message::{Origin, Role, StoredMessage};
use oshi_core::platform::{ChatKind, Platform};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::util::{SqlResultExt, fmt_ts, opt_ts, parse_id, parse_ts};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chat {
    pub id: ChatId,
    pub platform: Platform,
    pub external_id: String,
    pub kind: ChatKind,
    pub title: Option<String>,
    /// For private chats, the user on the other side.
    pub user_id: Option<UserId>,
    pub created_at: DateTime<Utc>,
    pub last_message_at: Option<DateTime<Utc>>,
}

fn row_chat(r: &Row<'_>) -> rusqlite::Result<Chat> {
    let id: String = r.get("id")?;
    let uid: Option<String> = r.get("user_id")?;
    let platform: String = r.get("platform")?;
    let kind: String = r.get("kind")?;
    let created: String = r.get("created_at")?;
    Ok(Chat {
        id: parse_id(&id)?,
        platform: Platform::new(platform),
        external_id: r.get("external_id")?,
        kind: ChatKind::parse(&kind),
        title: r.get("title")?,
        user_id: uid.map(|u| parse_id(&u)).transpose()?,
        created_at: parse_ts(&created),
        last_message_at: opt_ts(r.get("last_message_at")?),
    })
}

pub fn find(c: &Connection, platform: &Platform, external_id: &str) -> Result<Option<Chat>> {
    c.query_row(
        "SELECT * FROM chats WHERE platform = ?1 AND external_id = ?2",
        params![platform.as_str(), external_id],
        row_chat,
    )
    .optional()
    .db()
}

pub fn get(c: &Connection, id: &ChatId) -> Result<Option<Chat>> {
    c.query_row(
        "SELECT * FROM chats WHERE id = ?1",
        [id.to_string()],
        row_chat,
    )
    .optional()
    .db()
}

/// Returns the chat for a platform address, creating it on first contact.
pub fn get_or_create(
    c: &Connection,
    platform: &Platform,
    external_id: &str,
    kind: ChatKind,
    title: Option<&str>,
    user_id: Option<UserId>,
    now: DateTime<Utc>,
) -> Result<Chat> {
    if let Some(mut chat) = find(c, platform, external_id)? {
        if title.is_some() && chat.title.as_deref() != title {
            c.execute(
                "UPDATE chats SET title = ?2 WHERE id = ?1",
                params![chat.id.to_string(), title],
            )
            .db()?;
            chat.title = title.map(str::to_string);
        }
        if chat.user_id.is_none() && user_id.is_some() && kind == ChatKind::Private {
            c.execute(
                "UPDATE chats SET user_id = ?2 WHERE id = ?1",
                params![chat.id.to_string(), user_id.map(|u| u.to_string())],
            )
            .db()?;
            chat.user_id = user_id;
        }
        return Ok(chat);
    }
    let chat = Chat {
        id: ChatId::new(),
        platform: platform.clone(),
        external_id: external_id.to_string(),
        kind,
        title: title.map(str::to_string),
        user_id: if kind == ChatKind::Private {
            user_id
        } else {
            None
        },
        created_at: now,
        last_message_at: None,
    };
    c.execute(
        "INSERT INTO chats (id, platform, external_id, kind, title, user_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            chat.id.to_string(),
            chat.platform.as_str(),
            chat.external_id,
            chat.kind.as_str(),
            chat.title,
            chat.user_id.map(|u| u.to_string()),
            fmt_ts(&chat.created_at)
        ],
    )
    .db()?;
    Ok(chat)
}

pub fn list(c: &Connection) -> Result<Vec<Chat>> {
    let mut st = c
        .prepare("SELECT * FROM chats ORDER BY COALESCE(last_message_at, created_at) DESC")
        .db()?;
    st.query_map([], row_chat)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

/// Private chats with one user, most recently active first. Used to pick
/// where to write when she starts a conversation.
pub fn private_chats_of(c: &Connection, user: &UserId) -> Result<Vec<Chat>> {
    let mut st = c
        .prepare(
            "SELECT * FROM chats WHERE user_id = ?1 AND kind = 'private'
             ORDER BY COALESCE(last_message_at, created_at) DESC",
        )
        .db()?;
    st.query_map([user.to_string()], row_chat)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

fn row_msg(r: &Row<'_>) -> rusqlite::Result<StoredMessage> {
    let id: String = r.get("id")?;
    let chat: String = r.get("chat_id")?;
    let uid: Option<String> = r.get("user_id")?;
    let role: String = r.get("role")?;
    let origin: String = r.get("origin")?;
    let platform: String = r.get("platform")?;
    let created: String = r.get("created_at")?;
    let meta: String = r.get("meta")?;
    Ok(StoredMessage {
        id: parse_id(&id)?,
        chat_id: parse_id(&chat)?,
        user_id: uid.map(|u| parse_id(&u)).transpose()?,
        role: Role::parse(&role),
        origin: Origin::parse(&origin),
        platform: Platform::new(platform),
        content: r.get("content")?,
        created_at: parse_ts(&created),
        external_id: r.get("external_id")?,
        meta: serde_json::from_str(&meta).unwrap_or(serde_json::Value::Null),
    })
}

pub fn insert_message(c: &Connection, m: &StoredMessage) -> Result<()> {
    c.execute(
        "INSERT INTO messages (id, chat_id, user_id, role, origin, platform, content, external_id, created_at, meta)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            m.id.to_string(),
            m.chat_id.to_string(),
            m.user_id.map(|u| u.to_string()),
            m.role.as_str(),
            m.origin.as_str(),
            m.platform.as_str(),
            m.content,
            m.external_id,
            fmt_ts(&m.created_at),
            m.meta.to_string()
        ],
    )
    .db()?;
    c.execute(
        "UPDATE chats SET last_message_at = ?2 WHERE id = ?1 AND (last_message_at IS NULL OR last_message_at < ?2)",
        params![m.chat_id.to_string(), fmt_ts(&m.created_at)],
    )
    .db()?;
    Ok(())
}

/// Rewrites the text and metadata of a stored message, e.g. once a photo
/// has been described.
pub fn update_message(
    c: &Connection,
    id: &MessageId,
    content: &str,
    meta: &serde_json::Value,
) -> Result<bool> {
    Ok(c.execute(
        "UPDATE messages SET content = ?2, meta = ?3 WHERE id = ?1",
        params![id.to_string(), content, meta.to_string()],
    )
    .db()?
        > 0)
}

pub fn message(c: &Connection, id: &MessageId) -> Result<Option<StoredMessage>> {
    c.query_row(
        "SELECT * FROM messages WHERE id = ?1",
        [id.to_string()],
        row_msg,
    )
    .optional()
    .db()
}

/// Whether a platform message id was already stored (module retries).
pub fn has_external(c: &Connection, chat: &ChatId, external_id: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT 1 FROM messages WHERE chat_id = ?1 AND external_id = ?2 LIMIT 1",
        params![chat.to_string(), external_id],
        |_| Ok(()),
    )
    .optional()
    .db()?
    .is_some())
}

/// Last `limit` messages of a chat in chronological order.
pub fn recent(c: &Connection, chat: &ChatId, limit: usize) -> Result<Vec<StoredMessage>> {
    let mut st = c
        .prepare_cached(
            "SELECT * FROM messages WHERE chat_id = ?1 ORDER BY created_at DESC, id DESC LIMIT ?2",
        )
        .db()?;
    let mut v: Vec<StoredMessage> = st
        .query_map(params![chat.to_string(), limit as i64], row_msg)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()?;
    v.reverse();
    Ok(v)
}

/// Messages after `since`, chronological.
pub fn since(c: &Connection, chat: &ChatId, since: DateTime<Utc>) -> Result<Vec<StoredMessage>> {
    let mut st = c
        .prepare_cached(
            "SELECT * FROM messages WHERE chat_id = ?1 AND created_at > ?2 ORDER BY created_at, id",
        )
        .db()?;
    st.query_map(params![chat.to_string(), fmt_ts(&since)], row_msg)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

/// A page of history before `before` (newest first), for UIs.
pub fn page(
    c: &Connection,
    chat: &ChatId,
    before: Option<DateTime<Utc>>,
    limit: usize,
) -> Result<Vec<StoredMessage>> {
    let before = before.map(|b| fmt_ts(&b)).unwrap_or_else(|| "9999".into());
    let mut st = c
        .prepare("SELECT * FROM messages WHERE chat_id = ?1 AND created_at < ?2 ORDER BY created_at DESC LIMIT ?3")
        .db()?;
    st.query_map(params![chat.to_string(), before, limit as i64], row_msg)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

/// Time of the last message exchanged with this user on any platform.
pub fn last_interaction(c: &Connection, user: &UserId) -> Result<Option<DateTime<Utc>>> {
    let s: Option<String> = c
        .query_row(
            // Two indexed lookups instead of one OR over the join.
            "SELECT MAX(t) FROM (
                SELECT MAX(created_at) AS t FROM messages
                 WHERE user_id = ?1 AND role != 'system'
                UNION ALL
                SELECT MAX(m.created_at) FROM chats ch JOIN messages m ON m.chat_id = ch.id
                 WHERE ch.user_id = ?1 AND m.role != 'system'
             )",
            [user.to_string()],
            |r| r.get(0),
        )
        .db()?;
    Ok(opt_ts(s))
}

/// When each person last wrote, per platform.
pub fn last_user_messages(c: &Connection) -> Result<Vec<(UserId, Platform, DateTime<Utc>)>> {
    let mut st = c
        .prepare(
            "SELECT user_id, platform, MAX(created_at) FROM messages
              WHERE role = 'user' AND user_id IS NOT NULL GROUP BY user_id, platform",
        )
        .db()?;
    let rows = st
        .query_map([], |r| {
            let uid: String = r.get(0)?;
            let platform: String = r.get(1)?;
            let at: String = r.get(2)?;
            Ok((parse_id(&uid)?, Platform::new(platform), parse_ts(&at)))
        })
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()?;
    Ok(rows)
}

pub fn delete_chat(c: &Connection, id: &ChatId) -> Result<bool> {
    Ok(
        c.execute("DELETE FROM chats WHERE id = ?1", [id.to_string()])
            .db()?
            > 0,
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: SessionId,
    pub chat_id: ChatId,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub topic: Option<String>,
    pub summary: Option<String>,
}

fn row_session(r: &Row<'_>) -> rusqlite::Result<SessionRecord> {
    let id: String = r.get("id")?;
    let chat: String = r.get("chat_id")?;
    let started: String = r.get("started_at")?;
    Ok(SessionRecord {
        id: parse_id(&id)?,
        chat_id: parse_id(&chat)?,
        started_at: parse_ts(&started),
        ended_at: opt_ts(r.get("ended_at")?),
        topic: r.get("topic")?,
        summary: r.get("summary")?,
    })
}

pub fn start_session(c: &Connection, chat: &ChatId, now: DateTime<Utc>) -> Result<SessionRecord> {
    let s = SessionRecord {
        id: SessionId::new(),
        chat_id: *chat,
        started_at: now,
        ended_at: None,
        topic: None,
        summary: None,
    };
    c.execute(
        "INSERT INTO sessions (id, chat_id, started_at) VALUES (?1, ?2, ?3)",
        params![s.id.to_string(), s.chat_id.to_string(), fmt_ts(&now)],
    )
    .db()?;
    Ok(s)
}

/// Stores the running summary of a session (after a compaction) or closes it.
pub fn update_session(
    c: &Connection,
    id: &SessionId,
    topic: Option<&str>,
    summary: Option<&str>,
    ended_at: Option<DateTime<Utc>>,
) -> Result<()> {
    c.execute(
        "UPDATE sessions SET topic = COALESCE(?2, topic), summary = COALESCE(?3, summary),
         ended_at = COALESCE(?4, ended_at) WHERE id = ?1",
        params![
            id.to_string(),
            topic,
            summary,
            ended_at.as_ref().map(fmt_ts)
        ],
    )
    .db()?;
    Ok(())
}

pub fn last_session(c: &Connection, chat: &ChatId) -> Result<Option<SessionRecord>> {
    c.query_row(
        "SELECT * FROM sessions WHERE chat_id = ?1 ORDER BY started_at DESC LIMIT 1",
        [chat.to_string()],
        row_session,
    )
    .optional()
    .db()
}
