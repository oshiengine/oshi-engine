//! Deleting chats and people together with what is stored about them.

use oshi_core::Result;
use oshi_core::ids::{ChatId, ContactId, MediaId, MemoryId, UserId};
use rusqlite::{Connection, params};

use crate::util::{SqlResultExt, parse_id};

/// What [`forget`] removed. The memory and media ids are for copies the
/// caller keeps outside the database (vector index, files).
#[derive(Debug, Default)]
pub struct Forgotten {
    pub chats: usize,
    pub messages: usize,
    pub memories: Vec<MemoryId>,
    pub media: Vec<MediaId>,
    /// The person's contact and the people she learned about from them.
    pub contacts: Vec<ContactId>,
    pub user: bool,
}

/// Every chat whose other side is `user`, of any kind.
pub fn chats_of(c: &Connection, user: &UserId) -> Result<Vec<ChatId>> {
    let mut st = c.prepare("SELECT id FROM chats WHERE user_id = ?1").db()?;
    st.query_map([user.to_string()], |r| parse_id(&r.get::<_, String>(0)?))
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

/// In one transaction, deletes `chats` with their messages and sessions,
/// the memories written from them, their incidents, and files used only
/// there. With `user`, also that person's messages in other chats, the
/// memories about them, their uploads, and the user row; foreign keys take
/// their accounts, keys, logins, calendars, their contact and the contacts
/// learned in their chats with it. `keep_contact` (the time now) first turns
/// their contact into someone who is not a user, so it stays, and ties the
/// people learned from them to that contact, so they stay too. `keys` are settings
/// rows (runtime state) to drop too. Pinned and album files always stay.
pub fn forget(
    c: &mut Connection,
    chats: &[ChatId],
    user: Option<&UserId>,
    keys: &[String],
    keep_contact: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<Forgotten> {
    let list = serde_json::to_string(&chats.iter().map(|c| c.to_string()).collect::<Vec<_>>())?;
    let uid = user.map(|u| u.to_string());
    let keys = serde_json::to_string(keys)?;
    let tx = c.transaction().db()?;
    let mut out = Forgotten::default();

    const IN_CHATS: &str = "(SELECT value FROM json_each(?1))";
    let memories =
        format!("FROM memories WHERE chat_id IN {IN_CHATS} OR (?2 IS NOT NULL AND user_id = ?2)");
    out.memories = ids(&tx, &format!("SELECT id {memories}"), &list, &uid)?;
    tx.execute(&format!("DELETE {memories}"), params![list, uid])
        .db()?;

    let media = format!(
        "FROM media WHERE (chat_id IN {IN_CHATS} OR (?2 IS NOT NULL AND user_id = ?2))
           AND pinned = 0 AND id NOT IN (SELECT media_id FROM album)
           AND NOT EXISTS (SELECT 1 FROM media_uses u
                           WHERE u.media_id = media.id AND u.chat_id NOT IN {IN_CHATS})"
    );
    out.media = ids(&tx, &format!("SELECT id {media}"), &list, &uid)?;
    tx.execute(&format!("DELETE {media}"), params![list, uid])
        .db()?;

    out.messages = tx
        .query_row(
            &format!("SELECT COUNT(*) FROM messages WHERE chat_id IN {IN_CHATS}"),
            [&list],
            |r| r.get::<_, i64>(0),
        )
        .db()? as usize;
    if let Some(u) = &uid {
        out.messages += tx
            .execute(
                &format!("DELETE FROM messages WHERE user_id = ?2 AND chat_id NOT IN {IN_CHATS}"),
                params![list, u],
            )
            .db()?;
    }
    tx.execute(
        &format!("DELETE FROM incidents WHERE chat_id IN {IN_CHATS}"),
        [&list],
    )
    .db()?;
    tx.execute(
        "DELETE FROM settings WHERE key IN (SELECT value FROM json_each(?1))",
        [&keys],
    )
    .db()?;
    // Messages, sessions and file uses go with their chat.
    out.chats = tx
        .execute(
            &format!("DELETE FROM chats WHERE id IN {IN_CHATS}"),
            [&list],
        )
        .db()?;
    if let (Some(u), Some(now)) = (user, keep_contact) {
        crate::contacts::detach_user(&tx, u, now)?;
    }
    if let Some(u) = &uid {
        out.contacts = ids(
            &tx,
            "SELECT id FROM contacts WHERE ?2 IS NOT NULL AND (user_id = ?2 OR learned_from = ?2)",
            &list,
            &uid,
        )?;
        out.user = tx.execute("DELETE FROM users WHERE id = ?1", [u]).db()? > 0;
    }
    tx.commit().db()?;
    Ok(out)
}

fn ids<T: std::str::FromStr>(
    c: &Connection,
    sql: &str,
    list: &str,
    uid: &Option<String>,
) -> Result<Vec<T>> {
    let mut st = c.prepare(sql).db()?;
    st.query_map(params![list, uid], |r| parse_id(&r.get::<_, String>(0)?))
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}
