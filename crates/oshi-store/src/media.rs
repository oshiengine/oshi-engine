//! Stored files (the bytes live in `<data>/media/<id>`), her photo album
//! and one-time account link codes.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::ids::{ChatId, MediaId, UserId};
use oshi_core::message::MediaInfo;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::util::{SqlResultExt, fmt_ts, parse_id, parse_ts};

/// Who uploaded a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaOwner {
    /// A platform module, e.g. a Telegram photo.
    Module,
    /// A client bound to one user.
    User,
    /// The engine or an admin: album pictures.
    Engine,
}

impl MediaOwner {
    pub fn as_str(self) -> &'static str {
        match self {
            MediaOwner::Module => "module",
            MediaOwner::User => "user",
            MediaOwner::Engine => "engine",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "module" => MediaOwner::Module,
            "user" => MediaOwner::User,
            _ => MediaOwner::Engine,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaRecord {
    pub id: MediaId,
    pub mime: String,
    pub size: u64,
    pub name: Option<String>,
    pub sha256: String,
    pub owner: MediaOwner,
    pub module_id: Option<String>,
    /// The uploader, or the user whose message it came with.
    pub user_id: Option<UserId>,
    /// Chat of the message it came with.
    pub chat_id: Option<ChatId>,
    /// Pinned files are never pruned.
    pub pinned: bool,
    pub created_at: DateTime<Utc>,
}

impl MediaRecord {
    pub fn info(&self) -> MediaInfo {
        MediaInfo {
            id: self.id.to_string(),
            mime: self.mime.clone(),
            size: self.size,
            name: self.name.clone(),
        }
    }
}

fn row_media(r: &Row<'_>) -> rusqlite::Result<MediaRecord> {
    let id: String = r.get("id")?;
    let owner: String = r.get("owner")?;
    let uid: Option<String> = r.get("user_id")?;
    let chat: Option<String> = r.get("chat_id")?;
    let created: String = r.get("created_at")?;
    Ok(MediaRecord {
        id: parse_id(&id)?,
        mime: r.get("mime")?,
        size: r.get::<_, i64>("size")?.max(0) as u64,
        name: r.get("name")?,
        sha256: r.get("sha256")?,
        owner: MediaOwner::parse(&owner),
        module_id: r.get("module_id")?,
        user_id: uid.map(|u| parse_id(&u)).transpose()?,
        chat_id: chat.map(|c| parse_id(&c)).transpose()?,
        pinned: r.get::<_, i64>("pinned")? != 0,
        created_at: parse_ts(&created),
    })
}

pub fn insert(c: &Connection, m: &MediaRecord) -> Result<()> {
    c.execute(
        "INSERT INTO media (id, mime, size, name, sha256, owner, module_id, user_id, chat_id, pinned, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            m.id.to_string(),
            m.mime,
            m.size as i64,
            m.name,
            m.sha256,
            m.owner.as_str(),
            m.module_id,
            m.user_id.map(|u| u.to_string()),
            m.chat_id.map(|c| c.to_string()),
            m.pinned as i64,
            fmt_ts(&m.created_at)
        ],
    )
    .db()?;
    Ok(())
}

pub fn get(c: &Connection, id: &MediaId) -> Result<Option<MediaRecord>> {
    c.query_row(
        "SELECT * FROM media WHERE id = ?1",
        [id.to_string()],
        row_media,
    )
    .optional()
    .db()
}

/// Ties a file to the message it came with.
pub fn claim(c: &Connection, id: &MediaId, user: &UserId, chat: &ChatId) -> Result<()> {
    c.execute(
        "UPDATE media SET chat_id = ?2, user_id = COALESCE(user_id, ?3) WHERE id = ?1",
        params![id.to_string(), chat.to_string(), user.to_string()],
    )
    .db()?;
    Ok(())
}

pub fn set_pinned(c: &Connection, id: &MediaId, pinned: bool) -> Result<()> {
    c.execute(
        "UPDATE media SET pinned = ?2 WHERE id = ?1",
        params![id.to_string(), pinned as i64],
    )
    .db()?;
    Ok(())
}

/// Records that the file was sent in a chat, so that chat's user may read it.
pub fn add_use(c: &Connection, id: &MediaId, chat: &ChatId) -> Result<()> {
    c.execute(
        "INSERT OR IGNORE INTO media_uses (media_id, chat_id) VALUES (?1, ?2)",
        params![id.to_string(), chat.to_string()],
    )
    .db()?;
    Ok(())
}

/// Whether a user-bound key may read a file: they uploaded it, or it was
/// sent in one of their chats.
pub fn user_can_read(c: &Connection, id: &MediaId, user: &UserId) -> Result<bool> {
    Ok(c.query_row(
        "SELECT 1 FROM media m WHERE m.id = ?1 AND (
            m.user_id = ?2
            OR m.chat_id IN (SELECT id FROM chats WHERE user_id = ?2)
            OR EXISTS (SELECT 1 FROM media_uses u JOIN chats ch ON ch.id = u.chat_id
                       WHERE u.media_id = m.id AND ch.user_id = ?2))",
        params![id.to_string(), user.to_string()],
        |_| Ok(()),
    )
    .optional()
    .db()?
    .is_some())
}

/// Unpinned files created before `before` that are not in the album.
pub fn expired(c: &Connection, before: DateTime<Utc>) -> Result<Vec<MediaId>> {
    let mut st = c
        .prepare(
            "SELECT id FROM media WHERE pinned = 0 AND created_at < ?1
             AND id NOT IN (SELECT media_id FROM album)",
        )
        .db()?;
    st.query_map([fmt_ts(&before)], |r| {
        let id: String = r.get(0)?;
        parse_id(&id)
    })
    .db()?
    .collect::<rusqlite::Result<_>>()
    .db()
}

pub fn delete(c: &Connection, id: &MediaId) -> Result<bool> {
    Ok(
        c.execute("DELETE FROM media WHERE id = ?1", [id.to_string()])
            .db()?
            > 0,
    )
}

// ---- album ------------------------------------------------------------------

/// A photo of her own she can send.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlbumEntry {
    pub id: i64,
    pub media_id: MediaId,
    /// What the photo shows, written by the owner. She picks photos by it.
    pub description: String,
    pub tags: Vec<String>,
    pub mime: String,
    pub size: u64,
    pub created_at: DateTime<Utc>,
}

fn row_album(r: &Row<'_>) -> rusqlite::Result<AlbumEntry> {
    let media: String = r.get("media_id")?;
    let tags: String = r.get("tags")?;
    let created: String = r.get("created_at")?;
    Ok(AlbumEntry {
        id: r.get("id")?,
        media_id: parse_id(&media)?,
        description: r.get("description")?,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        mime: r.get("mime")?,
        size: r.get::<_, i64>("size")?.max(0) as u64,
        created_at: parse_ts(&created),
    })
}

const ALBUM_SELECT: &str =
    "SELECT a.id, a.media_id, a.description, a.tags, a.created_at, m.mime, m.size
     FROM album a JOIN media m ON m.id = a.media_id";

pub fn album(c: &Connection) -> Result<Vec<AlbumEntry>> {
    let mut st = c.prepare(&format!("{ALBUM_SELECT} ORDER BY a.id")).db()?;
    st.query_map([], row_album)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

pub fn album_entry(c: &Connection, id: i64) -> Result<Option<AlbumEntry>> {
    c.query_row(&format!("{ALBUM_SELECT} WHERE a.id = ?1"), [id], row_album)
        .optional()
        .db()
}

/// Adds a file to the album and pins it. Returns the new entry id.
pub fn album_add(
    c: &Connection,
    media: &MediaId,
    description: &str,
    tags: &[String],
    now: DateTime<Utc>,
) -> Result<i64> {
    set_pinned(c, media, true)?;
    c.execute(
        "INSERT INTO album (media_id, description, tags, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![
            media.to_string(),
            description,
            serde_json::to_string(tags)?,
            fmt_ts(&now)
        ],
    )
    .db()?;
    Ok(c.last_insert_rowid())
}

pub fn album_update(
    c: &Connection,
    id: i64,
    description: Option<&str>,
    tags: Option<&[String]>,
) -> Result<bool> {
    let tags = tags.map(serde_json::to_string).transpose()?;
    Ok(c.execute(
        "UPDATE album SET description = COALESCE(?2, description), tags = COALESCE(?3, tags) WHERE id = ?1",
        params![id, description, tags],
    )
    .db()?
        > 0)
}

/// Removes an entry and unpins its file, which retention then removes.
pub fn album_remove(c: &Connection, id: i64) -> Result<bool> {
    let Some(entry) = album_entry(c, id)? else {
        return Ok(false);
    };
    c.execute("DELETE FROM album WHERE id = ?1", [id]).db()?;
    set_pinned(c, &entry.media_id, false)?;
    Ok(true)
}

// ---- link codes -------------------------------------------------------------

/// Stores the hash of a new link code. Keeps at most `keep` codes per user,
/// dropping the oldest.
pub fn add_link_code(
    c: &Connection,
    hash: &str,
    user: &UserId,
    now: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    keep: usize,
) -> Result<()> {
    c.execute(
        "DELETE FROM link_codes WHERE expires_at <= ?1",
        [fmt_ts(&now)],
    )
    .db()?;
    c.execute(
        "INSERT INTO link_codes (hash, user_id, created_at, expires_at) VALUES (?1, ?2, ?3, ?4)",
        params![hash, user.to_string(), fmt_ts(&now), fmt_ts(&expires_at)],
    )
    .db()?;
    c.execute(
        "DELETE FROM link_codes WHERE user_id = ?1 AND hash NOT IN (
             SELECT hash FROM link_codes WHERE user_id = ?1 ORDER BY created_at DESC LIMIT ?2)",
        params![user.to_string(), keep as i64],
    )
    .db()?;
    Ok(())
}

/// Uses up a code: returns its user when it exists and has not expired.
/// The code is deleted either way.
pub fn take_link_code(c: &Connection, hash: &str, now: DateTime<Utc>) -> Result<Option<UserId>> {
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT user_id, expires_at FROM link_codes WHERE hash = ?1",
            [hash],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .db()?;
    let Some((user, expires)) = row else {
        return Ok(None);
    };
    c.execute("DELETE FROM link_codes WHERE hash = ?1", [hash])
        .db()?;
    if parse_ts(&expires) <= now {
        return Ok(None);
    }
    Ok(Some(user.parse()?))
}

/// Files and bytes `user` uploaded since `since`.
pub fn uploads_since(c: &Connection, user: &UserId, since: DateTime<Utc>) -> Result<(u64, u64)> {
    c.query_row(
        "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM media
         WHERE user_id = ?1 AND owner = 'user' AND created_at > ?2",
        params![user.to_string(), fmt_ts(&since)],
        |r| {
            Ok((
                r.get::<_, i64>(0)?.max(0) as u64,
                r.get::<_, i64>(1)?.max(0) as u64,
            ))
        },
    )
    .db()
}

/// The user a valid code links to, leaving the code in place.
pub fn peek_link_code(c: &Connection, hash: &str, now: DateTime<Utc>) -> Result<Option<UserId>> {
    let user: Option<String> = c
        .query_row(
            "SELECT user_id FROM link_codes WHERE hash = ?1 AND expires_at > ?2",
            params![hash, fmt_ts(&now)],
            |r| r.get(0),
        )
        .optional()
        .db()?;
    user.map(|u| u.parse()).transpose()
}

/// Codes of a user that are still valid.
pub fn active_link_codes(c: &Connection, user: &UserId, now: DateTime<Utc>) -> Result<usize> {
    let n: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM link_codes WHERE user_id = ?1 AND expires_at > ?2",
            params![user.to_string(), fmt_ts(&now)],
            |r| r.get(0),
        )
        .db()?;
    Ok(n.max(0) as usize)
}
