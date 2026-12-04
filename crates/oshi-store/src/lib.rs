//! SQLite storage. One file (`oshi.db`) holds users, chats, messages, long
//! memory, API keys and small runtime state. Human-editable state (short
//! memory, user profiles, stance ledger, personality) lives in plain files
//! instead, see `oshi_core::paths`.
//!
//! All access goes through [`Db::call`], which runs the closure on the
//! blocking pool so async code never blocks on disk.

pub mod activities;
pub mod calendar;
pub mod chats;
pub mod contacts;
pub mod debug_log;
pub mod forget;
pub mod incidents;
pub mod invites;
pub mod keys;
pub mod life_events;
pub mod logins;
pub mod media;
pub mod memories;
mod migrations;
pub mod settings;
pub mod users;
mod util;

pub use migrations::latest as latest_schema_version;
pub use migrations::migrate_to;

use std::path::Path;
use std::sync::{Arc, Mutex};

use oshi_core::{Error, Result};
pub use rusqlite::Connection;

pub use chats::{Chat, SessionRecord};
pub use contacts::{Bond, Contact, ContactSource};
pub use debug_log::{DebugDb, DebugQuery, DebugStats};
pub use incidents::IncidentRow;
pub use keys::ApiKeyRecord;
pub use logins::LoginRecord;
pub use media::{AlbumEntry, MediaOwner, MediaRecord};
pub use memories::{MemoryKind, MemoryQuery, MemoryRecord};
pub use util::{SqlResultExt, fmt_ts, parse_ts};

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

impl Db {
    /// Opens (or creates) the database and applies pending migrations.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path).db()?;
        // SQLite gives the -wal and -shm files the mode of the database.
        oshi_core::paths::make_private(path, false)?;
        for ext in ["-wal", "-shm"] {
            let mut side = path.as_os_str().to_owned();
            side.push(ext);
            let side = std::path::PathBuf::from(side);
            if side.exists() {
                oshi_core::paths::make_private(&side, false)?;
            }
        }
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().db()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL").db()?;
        conn.pragma_update(None, "foreign_keys", "ON").db()?;
        conn.pragma_update(None, "synchronous", "NORMAL").db()?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).db()?;
        migrations::apply(&mut conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Runs `f` with exclusive access to the connection on the blocking pool.
    pub async fn call<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = conn
                .lock()
                .map_err(|_| Error::internal("database mutex poisoned"))?;
            f(&mut guard)
        })
        .await
        .map_err(|e| Error::internal(format!("database task failed: {e}")))?
    }

    /// Synchronous variant for CLI bootstrap code that runs outside a runtime.
    pub fn call_blocking<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Connection) -> Result<T>,
    {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| Error::internal("database mutex poisoned"))?;
        f(&mut guard)
    }

    /// Consistent copy of the database, safe while the engine is running.
    pub async fn backup_to(&self, dest: &Path) -> Result<()> {
        let dest = dest.to_path_buf();
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if dest.exists() {
            std::fs::remove_file(&dest)?;
        }
        self.call(move |c| {
            c.execute("VACUUM INTO ?1", [dest.to_string_lossy().as_ref()])
                .db()?;
            Ok(())
        })
        .await
    }

    pub fn schema_version(&self) -> Result<i64> {
        self.call_blocking(|c| c.query_row("PRAGMA user_version", [], |r| r.get(0)).db())
    }
}
