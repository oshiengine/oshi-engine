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
];

pub(crate) fn apply(conn: &mut Connection) -> Result<()> {
    let current: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .db()?;
    for (i, sql) in STEPS.iter().enumerate() {
        let version = i as i64 + 1;
        if version <= current {
            continue;
        }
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
