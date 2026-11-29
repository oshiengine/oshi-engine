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
