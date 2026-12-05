//! Schema migrations, tracked with `PRAGMA user_version`. Append new steps;
//! never edit a step that has shipped.

use oshi_core::Result;
use rusqlite::Connection;

use crate::util::SqlResultExt;

const STEPS: &[&str] = &[
    // 1: initial schema
    r#"
CREATE TABLE users (
    id TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'member',
    locale TEXT NOT NULL DEFAULT 'en',
    timezone TEXT,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);

CREATE TABLE identities (
    platform TEXT NOT NULL,
    external_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    display_name TEXT,
    username TEXT,
    PRIMARY KEY (platform, external_id)
);
CREATE INDEX identities_user ON identities(user_id);

CREATE TABLE user_features (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    feature TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    PRIMARY KEY (user_id, feature)
);

CREATE TABLE relationships (
    user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    affection REAL NOT NULL,
    trust REAL NOT NULL,
    familiarity REAL NOT NULL,
    irritation REAL NOT NULL,
    priority_bias REAL NOT NULL,
    last_interaction_at TEXT
);

CREATE TABLE api_keys (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    prefix TEXT NOT NULL UNIQUE,
    hash TEXT NOT NULL,
    level TEXT NOT NULL,
    scopes TEXT NOT NULL,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    module_id TEXT,
    created_at TEXT NOT NULL,
    last_used_at TEXT,
    expires_at TEXT,
    revoked_at TEXT
);

CREATE TABLE chats (
    id TEXT PRIMARY KEY,
    platform TEXT NOT NULL,
    external_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    title TEXT,
    user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL,
    last_message_at TEXT,
    UNIQUE (platform, external_id)
);

CREATE TABLE messages (
    id TEXT PRIMARY KEY,
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    role TEXT NOT NULL,
    origin TEXT NOT NULL,
    platform TEXT NOT NULL,
    content TEXT NOT NULL,
    external_id TEXT,
    created_at TEXT NOT NULL,
    meta TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX messages_chat_time ON messages(chat_id, created_at);
CREATE INDEX messages_user_time ON messages(user_id, created_at);

CREATE TABLE memories (
    id TEXT PRIMARY KEY,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    content TEXT NOT NULL,
    platform TEXT,
    chat_id TEXT,
    created_at TEXT NOT NULL,
    emotion TEXT NOT NULL,
    importance REAL NOT NULL DEFAULT 0.5,
    tags TEXT NOT NULL DEFAULT '[]',
    embedding BLOB,
    embedding_model TEXT,
    last_recalled_at TEXT,
    recall_count INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX memories_user ON memories(user_id, created_at);

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    started_at TEXT NOT NULL,
    ended_at TEXT,
    topic TEXT,
    summary TEXT
);
CREATE INDEX sessions_chat ON sessions(chat_id, started_at);

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE incidents (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    detail TEXT NOT NULL,
    chat_id TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX incidents_time ON incidents(created_at);

CREATE TABLE emotion_log (
    at TEXT NOT NULL,
    state TEXT NOT NULL
);
CREATE INDEX emotion_log_time ON emotion_log(at);
"#,
    // 2: media files, her photo album, account link codes
    r#"
CREATE TABLE media (
    id TEXT PRIMARY KEY,
    mime TEXT NOT NULL,
    size INTEGER NOT NULL,
    name TEXT,
    sha256 TEXT NOT NULL,
    owner TEXT NOT NULL,
    module_id TEXT,
    user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    chat_id TEXT REFERENCES chats(id) ON DELETE SET NULL,
    pinned INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);
CREATE INDEX media_prune ON media(pinned, created_at);
CREATE INDEX media_chat ON media(chat_id);

CREATE TABLE media_uses (
    media_id TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    PRIMARY KEY (media_id, chat_id)
);

CREATE TABLE album (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    media_id TEXT NOT NULL UNIQUE REFERENCES media(id) ON DELETE CASCADE,
    description TEXT NOT NULL,
    tags TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL
);

CREATE TABLE link_codes (
    hash TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);
CREATE INDEX link_codes_user ON link_codes(user_id, created_at);
"#,
    // 3: username and password logins for the web UI; their session keys
    r#"
CREATE TABLE logins (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE COLLATE NOCASE,
    password_hash TEXT NOT NULL,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    level TEXT NOT NULL,
    created_at TEXT NOT NULL,
    last_login_at TEXT,
    disabled INTEGER NOT NULL DEFAULT 0
);

ALTER TABLE api_keys ADD COLUMN login_id TEXT REFERENCES logins(id) ON DELETE CASCADE;
CREATE INDEX api_keys_login ON api_keys(login_id);
"#,
    // 4: invite codes for signing up from the web chat
    r#"
CREATE TABLE invites (
    id TEXT PRIMARY KEY,
    hash TEXT NOT NULL UNIQUE,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    note TEXT NOT NULL DEFAULT '',
    created_by TEXT,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    used_at TEXT,
    login_id TEXT REFERENCES logins(id) ON DELETE SET NULL
);
"#,
    // 5: calendars people connect, their events, follow-ups, and feeds of her schedule
    r#"
CREATE TABLE calendar_sources (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    url TEXT NOT NULL,
    username TEXT NOT NULL DEFAULT '',
    secret TEXT NOT NULL DEFAULT '',
    calendars TEXT NOT NULL DEFAULT '[]',
    enabled INTEGER NOT NULL DEFAULT 1,
    allow_private INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    last_sync_at TEXT,
    last_error TEXT,
    event_count INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX calendar_sources_user ON calendar_sources(user_id);

CREATE TABLE calendar_events (
    source_id TEXT NOT NULL REFERENCES calendar_sources(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    uid TEXT NOT NULL,
    start_at TEXT NOT NULL,
    end_at TEXT NOT NULL,
    all_day INTEGER NOT NULL,
    recurring INTEGER NOT NULL,
    summary TEXT NOT NULL,
    location TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (source_id, uid, start_at)
);
CREATE INDEX calendar_events_user ON calendar_events(user_id, start_at);

CREATE TABLE calendar_followups (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    event_key TEXT NOT NULL,
    summary TEXT NOT NULL,
    ended_at TEXT NOT NULL,
    at TEXT NOT NULL,
    PRIMARY KEY (user_id, event_key)
);

CREATE TABLE calendar_feeds (
    id TEXT PRIMARY KEY,
    hash TEXT NOT NULL UNIQUE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    last_fetch_at TEXT
);
"#,
    // 6: indexes for lookups that scanned whole tables
    r#"
CREATE INDEX messages_external ON messages(chat_id, external_id) WHERE external_id IS NOT NULL;
CREATE INDEX chats_user ON chats(user_id);
CREATE INDEX media_user ON media(user_id, created_at);
"#,
    // 7: her activities and who joins them
    r#"
CREATE TABLE activities (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    kind TEXT NOT NULL,
    start_at TEXT NOT NULL,
    end_at TEXT NOT NULL,
    status TEXT NOT NULL,
    decided_by TEXT NOT NULL,
    user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    chat_id TEXT REFERENCES chats(id) ON DELETE SET NULL,
    data TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX activities_time ON activities(end_at, start_at);

CREATE TABLE activity_people (
    activity_id TEXT NOT NULL REFERENCES activities(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    PRIMARY KEY (activity_id, user_id)
);
CREATE INDEX activity_people_user ON activity_people(user_id);
"#,
    // 8: contacts: every person she knows. A user's contact has the user's
    // id and takes over the relationship row; people who join activities
    // become contacts too. Copies first, drops the old tables after.
    r#"
CREATE TABLE contacts (
    id TEXT PRIMARY KEY,
    user_id TEXT UNIQUE REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    aliases TEXT NOT NULL DEFAULT '[]',
    relation TEXT NOT NULL DEFAULT '',
    how_met TEXT NOT NULL DEFAULT '',
    notes TEXT NOT NULL DEFAULT '',
    notes_prev TEXT,
    home_text TEXT NOT NULL DEFAULT '',
    birthday TEXT,
    affection REAL NOT NULL DEFAULT 0.3,
    trust REAL NOT NULL DEFAULT 0.3,
    familiarity REAL NOT NULL DEFAULT 0.0,
    irritation REAL NOT NULL DEFAULT 0.0,
    priority_bias REAL NOT NULL DEFAULT 0.0,
    last_interaction_at TEXT,
    source TEXT NOT NULL,
    learned_from TEXT REFERENCES users(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX contacts_learned ON contacts(learned_from);

INSERT INTO contacts (id, user_id, name, affection, trust, familiarity, irritation,
                      priority_bias, last_interaction_at, source, created_at, updated_at)
SELECT u.id, u.id, u.display_name,
       COALESCE(r.affection, 0.3), COALESCE(r.trust, 0.3), COALESCE(r.familiarity, 0.0),
       COALESCE(r.irritation, 0.0), COALESCE(r.priority_bias, 0.0), r.last_interaction_at,
       'migration', u.created_at, u.created_at
  FROM users u LEFT JOIN relationships r ON r.user_id = u.id;
DROP TABLE relationships;

CREATE TABLE contact_memories (
    contact_id TEXT NOT NULL REFERENCES contacts(id) ON DELETE CASCADE,
    memory_id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    PRIMARY KEY (contact_id, memory_id)
);
CREATE INDEX contact_memories_memory ON contact_memories(memory_id);

CREATE TABLE activity_contacts (
    activity_id TEXT NOT NULL REFERENCES activities(id) ON DELETE CASCADE,
    contact_id TEXT NOT NULL REFERENCES contacts(id) ON DELETE CASCADE,
    PRIMARY KEY (activity_id, contact_id)
);
CREATE INDEX activity_contacts_contact ON activity_contacts(contact_id);
INSERT INTO activity_contacts (activity_id, contact_id)
SELECT activity_id, user_id FROM activity_people;
DROP TABLE activity_people;
"#,
    // 9: her own events: what is kept on top of their activity, and the
    // people she invites with their answers
    r#"
CREATE TABLE life_events (
    activity_id TEXT PRIMARY KEY REFERENCES activities(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    origin TEXT NOT NULL,
    roll_date TEXT,
    outcome TEXT,
    outcome_at TEXT,
    before_user TEXT REFERENCES users(id) ON DELETE SET NULL,
    before_at TEXT,
    after_user TEXT REFERENCES users(id) ON DELETE SET NULL,
    after_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX life_events_created ON life_events(created_at);

CREATE TABLE life_event_guests (
    activity_id TEXT NOT NULL REFERENCES life_events(activity_id) ON DELETE CASCADE,
    contact_id TEXT NOT NULL REFERENCES contacts(id) ON DELETE CASCADE,
    status TEXT NOT NULL,
    queued_at TEXT,
    invited_at TEXT,
    platform TEXT,
    chat_id TEXT REFERENCES chats(id) ON DELETE SET NULL,
    answered_at TEXT,
    PRIMARY KEY (activity_id, contact_id)
);
CREATE INDEX life_event_guests_contact ON life_event_guests(contact_id);
"#,
    // 10: the message log reads every chat newest first
    r#"
CREATE INDEX messages_time ON messages(created_at, id);
"#,
    // 11: people she heard of from a user who was deleted but kept as a
    // contact point at that contact, so they stay and go with it
    r#"
ALTER TABLE contacts ADD COLUMN learned_from_contact TEXT REFERENCES contacts(id) ON DELETE CASCADE;
CREATE INDEX contacts_learned_contact ON contacts(learned_from_contact);
"#,
];

pub(crate) fn apply(conn: &mut Connection) -> Result<()> {
    migrate_to(conn, latest())
}

/// Applies the steps up to `version`, for checking how an older database
/// moves forward.
pub fn migrate_to(conn: &mut Connection, version: i64) -> Result<()> {
    let current: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .db()?;
    for (i, sql) in STEPS.iter().enumerate() {
        let version_i = i as i64 + 1;
        if version_i <= current || version_i > version {
            continue;
        }
        let version = version_i;
        let tx = conn.transaction().db()?;
        tx.execute_batch(sql).db()?;
        tx.pragma_update(None, "user_version", version).db()?;
        tx.commit().db()?;
        tracing::info!(version, "applied database migration");
    }
    Ok(())
}

/// Latest schema version this build knows about.
pub fn latest() -> i64 {
    STEPS.len() as i64
}
