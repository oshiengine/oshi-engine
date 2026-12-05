//! Contacts: every person she knows. A user has exactly one contact, with
//! the same id as the user; it holds the relationship values and her notes
//! about them. People who exist only in her life are contacts without a
//! user. A user's name is read from the user row, so a rename shows here.

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::emotion::Relationship;
use oshi_core::ids::{ContactId, MemoryId, UserId};
use oshi_core::platform::Platform;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::memories::MemoryRecord;
use crate::util::{SqlResultExt, fmt_ts, opt_ts, parse_id, parse_ts};

/// Where a contact came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactSource {
    /// Added or last edited by the owner.
    Owner,
    /// She talked about them herself ("my friend Sara").
    Her,
    /// Someone told her about them (`learned_from`).
    Told,
    /// Made with a user.
    User,
    /// Made from a user when contacts were introduced.
    Migration,
}

impl ContactSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ContactSource::Owner => "owner",
            ContactSource::Her => "her",
            ContactSource::Told => "told",
            ContactSource::User => "user",
            ContactSource::Migration => "migration",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "owner" => ContactSource::Owner,
            "her" => ContactSource::Her,
            "told" => ContactSource::Told,
            "migration" => ContactSource::Migration,
            _ => ContactSource::User,
        }
    }
}

/// How she feels about someone, the numbers of [`Relationship`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bond {
    pub affection: f32,
    pub trust: f32,
    pub familiarity: f32,
    pub irritation: f32,
    pub priority_bias: f32,
    pub last_interaction_at: Option<DateTime<Utc>>,
}

impl Default for Bond {
    fn default() -> Self {
        Self::from(&Relationship::new(UserId::default()))
    }
}

impl From<&Relationship> for Bond {
    fn from(r: &Relationship) -> Self {
        Self {
            affection: r.affection,
            trust: r.trust,
            familiarity: r.familiarity,
            irritation: r.irritation,
            priority_bias: r.priority_bias,
            last_interaction_at: r.last_interaction_at,
        }
    }
}

impl Bond {
    /// The bond as a [`Relationship`]; `user` only names it.
    pub fn relationship(&self, user: UserId) -> Relationship {
        Relationship {
            user_id: user,
            affection: self.affection,
            trust: self.trust,
            familiarity: self.familiarity,
            irritation: self.irritation,
            priority_bias: self.priority_bias,
            last_interaction_at: self.last_interaction_at,
        }
    }

    pub fn preference(&self) -> f32 {
        self.relationship(UserId::default()).preference()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contact {
    pub id: ContactId,
    pub user_id: Option<UserId>,
    pub name: String,
    /// Other names she uses for them.
    pub aliases: Vec<String>,
    /// Who they are to her, in words: friend, sister, coworker.
    pub relation: String,
    /// How she knows them.
    pub how_met: String,
    /// Her notes about them.
    pub notes: String,
    /// Where they live, in words, when no place is set.
    pub home_text: String,
    /// `MM-DD` or `YYYY-MM-DD`.
    pub birthday: Option<String>,
    pub bond: Bond,
    pub source: ContactSource,
    /// The user whose chats she learned about them in.
    pub learned_from: Option<UserId>,
    /// The contact that user became when they were deleted and kept.
    #[serde(default)]
    pub learned_from_contact: Option<ContactId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Contact {
    /// A new contact for someone who is not a user.
    pub fn person(name: &str, source: ContactSource, now: DateTime<Utc>) -> Self {
        Self {
            id: ContactId::new(),
            user_id: None,
            name: name.to_string(),
            aliases: Vec::new(),
            relation: String::new(),
            how_met: String::new(),
            notes: String::new(),
            home_text: String::new(),
            birthday: None,
            bond: Bond::default(),
            source,
            learned_from: None,
            learned_from_contact: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// Name and aliases.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.name.as_str()).chain(self.aliases.iter().map(String::as_str))
    }

    /// Someone she heard of from another person, a user or one who is
    /// gone, rather than one of her own people.
    pub fn told(&self) -> bool {
        self.learned_from.is_some() || self.learned_from_contact.is_some()
    }
}

const SELECT: &str = "SELECT c.*, u.display_name AS user_name FROM contacts c
    LEFT JOIN users u ON u.id = c.user_id";

fn row_contact(r: &Row<'_>) -> rusqlite::Result<Contact> {
    let id: String = r.get("id")?;
    let user: Option<String> = r.get("user_id")?;
    let learned: Option<String> = r.get("learned_from")?;
    let learned_contact: Option<String> = r.get("learned_from_contact")?;
    let aliases: String = r.get("aliases")?;
    let source: String = r.get("source")?;
    let user_name: Option<String> = r.get("user_name")?;
    Ok(Contact {
        id: parse_id(&id)?,
        user_id: user.map(|u| parse_id(&u)).transpose()?,
        name: user_name.unwrap_or(r.get("name")?),
        aliases: serde_json::from_str(&aliases).unwrap_or_default(),
        relation: r.get("relation")?,
        how_met: r.get("how_met")?,
        notes: r.get("notes")?,
        home_text: r.get("home_text")?,
        birthday: r.get("birthday")?,
        bond: Bond {
            affection: r.get::<_, f64>("affection")? as f32,
            trust: r.get::<_, f64>("trust")? as f32,
            familiarity: r.get::<_, f64>("familiarity")? as f32,
            irritation: r.get::<_, f64>("irritation")? as f32,
            priority_bias: r.get::<_, f64>("priority_bias")? as f32,
            last_interaction_at: opt_ts(r.get("last_interaction_at")?),
        },
        source: ContactSource::parse(&source),
        learned_from: learned.map(|u| parse_id(&u)).transpose()?,
        learned_from_contact: learned_contact.map(|k| parse_id(&k)).transpose()?,
        created_at: parse_ts(&r.get::<_, String>("created_at")?),
        updated_at: parse_ts(&r.get::<_, String>("updated_at")?),
    })
}

pub fn get(c: &Connection, id: &ContactId) -> Result<Option<Contact>> {
    c.query_row(
        &format!("{SELECT} WHERE c.id = ?1"),
        [id.to_string()],
        row_contact,
    )
    .optional()
    .db()
}

pub fn by_user(c: &Connection, user: &UserId) -> Result<Option<Contact>> {
    c.query_row(
        &format!("{SELECT} WHERE c.user_id = ?1"),
        [user.to_string()],
        row_contact,
    )
    .optional()
    .db()
}

/// Every contact, users first, then by name.
pub fn list(c: &Connection) -> Result<Vec<Contact>> {
    let mut st = c
        .prepare(&format!(
            "{SELECT} ORDER BY c.user_id IS NULL, COALESCE(u.display_name, c.name) COLLATE NOCASE"
        ))
        .db()?;
    st.query_map([], row_contact)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

pub fn insert(c: &Connection, k: &Contact) -> Result<()> {
    c.execute(
        "INSERT INTO contacts (id, user_id, name, aliases, relation, how_met, notes, home_text,
            birthday, affection, trust, familiarity, irritation, priority_bias, last_interaction_at,
            source, learned_from, created_at, updated_at, learned_from_contact)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
        params![
            k.id.to_string(),
            k.user_id.map(|u| u.to_string()),
            k.name,
            serde_json::to_string(&k.aliases)?,
            k.relation,
            k.how_met,
            k.notes,
            k.home_text,
            k.birthday,
            k.bond.affection as f64,
            k.bond.trust as f64,
            k.bond.familiarity as f64,
            k.bond.irritation as f64,
            k.bond.priority_bias as f64,
            k.bond.last_interaction_at.as_ref().map(fmt_ts),
            k.source.as_str(),
            k.learned_from.map(|u| u.to_string()),
            fmt_ts(&k.created_at),
            fmt_ts(&k.updated_at),
            k.learned_from_contact.map(|c| c.to_string()),
        ],
    )
    .db()?;
    Ok(())
}

/// Saves the fields a person edits: names, relation, how they met, home
/// text, birthday, the bond and the source. Notes go through
/// [`set_notes`]. A user's name is saved on the user too.
pub fn update(c: &Connection, k: &Contact) -> Result<bool> {
    let n = c
        .execute(
            "UPDATE contacts SET name = ?2, aliases = ?3, relation = ?4, how_met = ?5,
                home_text = ?6, birthday = ?7, affection = ?8, trust = ?9, familiarity = ?10,
                irritation = ?11, priority_bias = ?12, source = ?13, updated_at = ?14
             WHERE id = ?1",
            params![
                k.id.to_string(),
                k.name,
                serde_json::to_string(&k.aliases)?,
                k.relation,
                k.how_met,
                k.home_text,
                k.birthday,
                k.bond.affection as f64,
                k.bond.trust as f64,
                k.bond.familiarity as f64,
                k.bond.irritation as f64,
                k.bond.priority_bias as f64,
                k.source.as_str(),
                fmt_ts(&k.updated_at),
            ],
        )
        .db()?;
    if n > 0
        && let Some(u) = k.user_id
    {
        c.execute(
            "UPDATE users SET display_name = ?2 WHERE id = ?1",
            params![u.to_string(), k.name],
        )
        .db()?;
    }
    Ok(n > 0)
}

/// Replaces her notes, keeping the old text as the previous version.
pub fn set_notes(c: &Connection, id: &ContactId, text: &str, now: DateTime<Utc>) -> Result<bool> {
    Ok(c.execute(
        "UPDATE contacts SET notes_prev = notes, notes = ?2, updated_at = ?3 WHERE id = ?1",
        params![id.to_string(), text, fmt_ts(&now)],
    )
    .db()?
        > 0)
}

pub fn delete(c: &Connection, id: &ContactId) -> Result<bool> {
    Ok(
        c.execute("DELETE FROM contacts WHERE id = ?1", [id.to_string()])
            .db()?
            > 0,
    )
}

/// The user's contact, made from the user row when it is missing.
pub fn ensure_for_user(c: &Connection, user: &UserId) -> Result<()> {
    let rel = Relationship::new(*user);
    c.execute(
        "INSERT OR IGNORE INTO contacts (id, user_id, name, affection, trust, familiarity,
            irritation, priority_bias, source, created_at, updated_at)
         SELECT id, id, display_name, ?2, ?3, ?4, ?5, ?6, 'user', created_at, created_at
           FROM users WHERE id = ?1",
        params![
            user.to_string(),
            rel.affection as f64,
            rel.trust as f64,
            rel.familiarity as f64,
            rel.irritation as f64,
            rel.priority_bias as f64,
        ],
    )
    .db()?;
    Ok(())
}

/// Every user without a contact gets one.
pub fn ensure_all_users(c: &Connection) -> Result<usize> {
    let rel = Relationship::new(UserId::default());
    c.execute(
        "INSERT OR IGNORE INTO contacts (id, user_id, name, affection, trust, familiarity,
            irritation, priority_bias, source, created_at, updated_at)
         SELECT id, id, display_name, ?1, ?2, ?3, ?4, ?5, 'user', created_at, created_at
           FROM users WHERE id NOT IN (SELECT user_id FROM contacts WHERE user_id IS NOT NULL)",
        params![
            rel.affection as f64,
            rel.trust as f64,
            rel.familiarity as f64,
            rel.irritation as f64,
            rel.priority_bias as f64,
        ],
    )
    .db()
}

/// Notes from a file of before contacts. Kept as they are when the contact
/// has none; otherwise added under its notes unless they are in there
/// already. `prev` becomes the previous version when there was none.
/// False when the user has no contact.
pub fn import_notes(
    c: &Connection,
    user: &UserId,
    text: &str,
    prev: &str,
    now: DateTime<Utc>,
) -> Result<bool> {
    let Some(k) = by_user(c, user)? else {
        return Ok(false);
    };
    let text = text.trim();
    let notes = if k.notes.trim().is_empty() {
        text.to_string()
    } else if text.is_empty() || k.notes.contains(text) {
        k.notes.clone()
    } else {
        format!("{}\n\n{text}", k.notes.trim_end())
    };
    c.execute(
        "UPDATE contacts SET notes = ?2, notes_prev = COALESCE(notes_prev, NULLIF(?3, '')),
            updated_at = ?4
         WHERE id = ?1",
        params![k.id.to_string(), notes, prev.trim(), fmt_ts(&now)],
    )
    .db()?;
    Ok(true)
}

/// The relationship numbers of a user's contact.
pub fn bond_of_user(c: &Connection, user: &UserId) -> Result<Option<Bond>> {
    Ok(by_user(c, user)?.map(|k| k.bond))
}

/// Saves the relationship numbers of a user's contact.
pub fn set_bond_of_user(c: &Connection, r: &Relationship) -> Result<()> {
    ensure_for_user(c, &r.user_id)?;
    c.execute(
        "UPDATE contacts SET affection = ?2, trust = ?3, familiarity = ?4, irritation = ?5,
            priority_bias = ?6, last_interaction_at = ?7
         WHERE user_id = ?1",
        params![
            r.user_id.to_string(),
            r.affection as f64,
            r.trust as f64,
            r.familiarity as f64,
            r.irritation as f64,
            r.priority_bias as f64,
            r.last_interaction_at.as_ref().map(fmt_ts),
        ],
    )
    .db()?;
    Ok(())
}

/// Every user contact's relationship.
pub fn user_bonds(c: &Connection) -> Result<Vec<Relationship>> {
    let mut st = c
        .prepare(&format!("{SELECT} WHERE c.user_id IS NOT NULL"))
        .db()?;
    let list: Vec<Contact> = st
        .query_map([], row_contact)
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()?;
    Ok(list
        .into_iter()
        .filter_map(|k| k.user_id.map(|u| k.bond.relationship(u)))
        .collect())
}

/// Before a user is deleted: their contact stays as someone who is not a
/// user, under the name they had. The people she heard of from them stay
/// too, tied to that contact instead of the user, so the user's delete
/// does not take them.
pub fn detach_user(c: &Connection, user: &UserId, now: DateTime<Utc>) -> Result<bool> {
    c.execute(
        "UPDATE contacts SET learned_from = NULL,
            learned_from_contact = (SELECT id FROM contacts WHERE user_id = ?1)
         WHERE learned_from = ?1 AND EXISTS (SELECT 1 FROM contacts WHERE user_id = ?1)",
        [user.to_string()],
    )
    .db()?;
    Ok(c.execute(
        "UPDATE contacts SET user_id = NULL, updated_at = ?2,
            name = COALESCE((SELECT display_name FROM users WHERE id = ?1), name)
         WHERE user_id = ?1",
        params![user.to_string(), fmt_ts(&now)],
    )
    .db()?
        > 0)
}

/// The people she heard of from a kept contact, who go when it does.
pub fn learned_from_contact(c: &Connection, contact: &ContactId) -> Result<Vec<ContactId>> {
    let mut st = c
        .prepare("SELECT id FROM contacts WHERE learned_from_contact = ?1")
        .db()?;
    st.query_map([contact.to_string()], |r| parse_id(&r.get::<_, String>(0)?))
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

/// Ties a memory to a contact. False when either is gone.
pub fn link_memory(c: &Connection, contact: &ContactId, memory: &MemoryId) -> Result<bool> {
    let ok = c
        .execute(
            "INSERT OR IGNORE INTO contact_memories (contact_id, memory_id)
             SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM contacts WHERE id = ?1)
                             AND EXISTS (SELECT 1 FROM memories WHERE id = ?2)",
            params![contact.to_string(), memory.to_string()],
        )
        .db()?;
    Ok(ok > 0)
}

pub fn unlink_memory(c: &Connection, contact: &ContactId, memory: &MemoryId) -> Result<bool> {
    Ok(c.execute(
        "DELETE FROM contact_memories WHERE contact_id = ?1 AND memory_id = ?2",
        params![contact.to_string(), memory.to_string()],
    )
    .db()?
        > 0)
}

/// A contact's memories, newest first: memories about the user (their
/// `user_id`) and memories tied to the contact. `only_user` keeps those
/// about that user, or about nobody and from their private chats.
pub fn memories_of(
    c: &Connection,
    k: &Contact,
    only_user: Option<UserId>,
    limit: usize,
) -> Result<Vec<MemoryRecord>> {
    let mut st = c
        .prepare(
            "SELECT * FROM memories
              WHERE ((?2 IS NOT NULL AND user_id = ?2)
                     OR id IN (SELECT memory_id FROM contact_memories WHERE contact_id = ?1))
                AND (?3 IS NULL OR user_id = ?3
                     OR (user_id IS NULL AND chat_id IN (SELECT id FROM chats WHERE user_id = ?3)))
              ORDER BY created_at DESC LIMIT ?4",
        )
        .db()?;
    st.query_map(
        params![
            k.id.to_string(),
            k.user_id.map(|u| u.to_string()),
            only_user.map(|u| u.to_string()),
            limit as i64
        ],
        crate::memories::row_memory,
    )
    .db()?
    .collect::<rusqlite::Result<_>>()
    .db()
}

/// How many memories [`memories_of`] would give without a limit.
pub fn memory_count(c: &Connection, k: &Contact) -> Result<usize> {
    c.query_row(
        "SELECT COUNT(*) FROM memories
          WHERE (?2 IS NOT NULL AND user_id = ?2)
             OR id IN (SELECT memory_id FROM contact_memories WHERE contact_id = ?1)",
        params![k.id.to_string(), k.user_id.map(|u| u.to_string())],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n as usize)
    .db()
}

/// The ids of the memories tied to a contact.
pub fn linked_memories(c: &Connection, contact: &ContactId) -> Result<Vec<MemoryId>> {
    let mut st = c
        .prepare("SELECT memory_id FROM contact_memories WHERE contact_id = ?1")
        .db()?;
    st.query_map([contact.to_string()], |r| parse_id(&r.get::<_, String>(0)?))
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
}

/// When a user last wrote to her, and on which app.
pub fn last_talked(c: &Connection, user: &UserId) -> Result<Option<(DateTime<Utc>, Platform)>> {
    c.query_row(
        "SELECT created_at, platform FROM messages
          WHERE user_id = ?1 AND role = 'user' ORDER BY created_at DESC LIMIT 1",
        [user.to_string()],
        |r| {
            Ok((
                parse_ts(&r.get::<_, String>(0)?),
                Platform::new(r.get::<_, String>(1)?),
            ))
        },
    )
    .optional()
    .db()
}

/// When she last spoke with a user in novel mode, face to face.
pub fn last_met_novel(c: &Connection, user: &UserId) -> Result<Option<DateTime<Utc>>> {
    let s: Option<String> = c
        .query_row(
            "SELECT MAX(m.created_at) FROM chats ch JOIN messages m ON m.chat_id = ch.id
              WHERE ch.user_id = ?1 AND ch.platform = 'novel' AND m.role = 'assistant'",
            [user.to_string()],
            |r| r.get(0),
        )
        .db()?;
    Ok(opt_ts(s))
}

/// The last activity with a contact that ended before `now` and was not
/// cancelled: its title and end.
pub fn last_activity_with(
    c: &Connection,
    contact: &ContactId,
    now: DateTime<Utc>,
) -> Result<Option<(String, DateTime<Utc>)>> {
    c.query_row(
        "SELECT a.title, a.end_at FROM activities a
           JOIN activity_contacts p ON p.activity_id = a.id
          WHERE p.contact_id = ?1 AND a.status != 'cancelled' AND a.end_at <= ?2
          ORDER BY a.end_at DESC LIMIT 1",
        params![contact.to_string(), fmt_ts(&now)],
        |r| Ok((r.get::<_, String>(0)?, parse_ts(&r.get::<_, String>(1)?))),
    )
    .optional()
    .db()
}

/// Moves what was learned in one user's chats to another user, when a
/// guest's account is linked to someone.
pub fn move_learned(c: &Connection, from: &UserId, to: &UserId) -> Result<()> {
    c.execute(
        "UPDATE contacts SET learned_from = ?2 WHERE learned_from = ?1",
        params![from.to_string(), to.to_string()],
    )
    .db()?;
    Ok(())
}
