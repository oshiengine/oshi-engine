//! Plain-file memories: the short memory note and one profile per user.
//! Both are Markdown so the owner can read and edit them by hand. Every
//! write keeps the previous version next to the file (`*.prev`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use oshi_core::ids::UserId;
use oshi_core::paths::{DataPaths, write_atomic};
use oshi_core::{Error, Result};

use crate::sanitize;

fn read_or_empty(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e.into()),
    }
}

fn prev_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".prev");
    PathBuf::from(p)
}

/// Cleans a note that is to replace `old` (sanitized like any memory
/// document) and, unless `force`, lets the watcher refuse a rewrite that
/// looks broken next to the old text. Returns the text to store.
pub fn guard_note(old: &str, new: &str, max_chars: usize, force: bool) -> Result<String> {
    let clean = sanitize::sanitize_document(new).map_err(|r| Error::invalid(r.to_string()))?;
    if !force {
        oshi_watcher::memory_guard::check_rewrite(old, &clean, max_chars)
            .map_err(|i| Error::invalid(format!("memory write rejected: {}", i.detail)))?;
    }
    Ok(clean)
}

/// Writes a memory document after sanitizing and checking it against the
/// previous version. Returns the text actually written.
fn guarded_write(path: &Path, new: &str, max_chars: usize, force: bool) -> Result<String> {
    let old = read_or_empty(path)?;
    let clean = guard_note(&old, new, max_chars, force)?;
    if !old.is_empty() {
        write_atomic(&prev_path(path), old.as_bytes())?;
    }
    write_atomic(path, clean.as_bytes())?;
    Ok(clean)
}

/// The note she reads every time she opens a chat.
#[derive(Debug, Clone)]
pub struct ShortMemory {
    path: PathBuf,
    max_chars: Arc<AtomicUsize>,
}

impl ShortMemory {
    pub fn new(paths: &DataPaths, max_chars: usize) -> Self {
        Self {
            path: paths.short_memory(),
            max_chars: Arc::new(AtomicUsize::new(max_chars)),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn max_chars(&self) -> usize {
        self.max_chars.load(Ordering::Relaxed)
    }

    /// Changes the size limit for later writes.
    pub fn set_max_chars(&self, n: usize) {
        self.max_chars.store(n, Ordering::Relaxed);
    }

    pub fn read(&self) -> Result<String> {
        read_or_empty(&self.path)
    }

    /// Background rewrite. Rejected when the watcher thinks the new text
    /// is broken (much shorter, looping, garbage).
    pub fn write(&self, text: &str) -> Result<String> {
        guarded_write(&self.path, text, self.max_chars(), false)
    }

    /// Manual edit from the owner; skips the shrink check.
    pub fn write_manual(&self, text: &str) -> Result<String> {
        guarded_write(&self.path, text, self.max_chars() * 2, true)
    }

    /// Restores the previous version.
    pub fn restore_previous(&self) -> Result<()> {
        let prev = prev_path(&self.path);
        let text = std::fs::read(&prev)?;
        write_atomic(&self.path, &text)?;
        Ok(())
    }
}

/// Her notes about each user as files, `memory/users/<id>.md`, from before
/// contacts held them. The engine only reads them once, to move them into
/// the contacts, and deletes the copies it keeps with the person.
#[derive(Debug, Clone)]
pub struct UserProfiles {
    paths: DataPaths,
    max_chars: Arc<AtomicUsize>,
}

impl UserProfiles {
    pub fn new(paths: &DataPaths, max_chars: usize) -> Self {
        Self {
            paths: paths.clone(),
            max_chars: Arc::new(AtomicUsize::new(max_chars)),
        }
    }

    /// Changes the size limit for later writes.
    pub fn set_max_chars(&self, n: usize) {
        self.max_chars.store(n, Ordering::Relaxed);
    }

    fn limit(&self) -> usize {
        self.max_chars.load(Ordering::Relaxed)
    }

    pub fn read(&self, user: &UserId) -> Result<String> {
        read_or_empty(&self.paths.user_profile(user))
    }

    pub fn write(&self, user: &UserId, text: &str) -> Result<String> {
        guarded_write(&self.paths.user_profile(user), text, self.limit(), false)
    }

    pub fn write_manual(&self, user: &UserId, text: &str) -> Result<String> {
        guarded_write(&self.paths.user_profile(user), text, self.limit() * 2, true)
    }

    /// The previous version, when one was kept.
    pub fn read_previous(&self, user: &UserId) -> Result<String> {
        read_or_empty(&prev_path(&self.paths.user_profile(user)))
    }

    /// Where moved files are kept.
    pub fn migrated_dir(&self) -> PathBuf {
        self.paths.user_profiles_dir().join("migrated")
    }

    /// Moves the file and its previous version out of the way, into
    /// `migrated/`. A file already there keeps its place; the new one
    /// gets a number.
    pub fn retire(&self, user: &UserId) -> Result<()> {
        let dir = self.migrated_dir();
        std::fs::create_dir_all(&dir)?;
        for from in [
            self.paths.user_profile(user),
            prev_path(&self.paths.user_profile(user)),
        ] {
            if !from.exists() {
                continue;
            }
            let name = from
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let mut to = dir.join(&name);
            let mut n = 1;
            while to.exists() {
                to = dir.join(format!("{name}.{n}"));
                n += 1;
            }
            std::fs::rename(&from, &to)?;
        }
        Ok(())
    }

    /// Every user with a notes file.
    pub fn users_with_files(&self) -> Vec<UserId> {
        let Ok(rd) = std::fs::read_dir(self.paths.user_profiles_dir()) else {
            return Vec::new();
        };
        rd.flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.strip_suffix(".md")?.parse().ok()
            })
            .collect()
    }

    /// Deletes the file, its previous version and the moved copies.
    pub fn delete(&self, user: &UserId) -> Result<()> {
        let mut paths = vec![
            self.paths.user_profile(user),
            prev_path(&self.paths.user_profile(user)),
        ];
        if let Ok(rd) = std::fs::read_dir(self.migrated_dir()) {
            let prefix = format!("{user}.md");
            paths.extend(
                rd.flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
                    .map(|e| e.path()),
            );
        }
        for p in paths {
            match std::fs::remove_file(&p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}
