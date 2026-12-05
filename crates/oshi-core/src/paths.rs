//! Layout of the data directory. One directory holds everything an instance
//! owns, so a backup is a copy of it.

use std::path::{Path, PathBuf};

use crate::ids::{MediaId, UserId};

#[derive(Debug, Clone)]
pub struct DataPaths {
    pub root: PathBuf,
}

impl DataPaths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Default location: `$OSHI_HOME`, else the platform data dir
    /// (`~/.local/share/oshi` on Linux).
    pub fn default_root() -> PathBuf {
        if let Ok(p) = std::env::var("OSHI_HOME")
            && !p.trim().is_empty()
        {
            return PathBuf::from(p);
        }
        if let Ok(home) = std::env::var("XDG_DATA_HOME")
            && !home.trim().is_empty()
        {
            return Path::new(&home).join("oshi");
        }
        if let Ok(home) = std::env::var("HOME") {
            return Path::new(&home).join(".local/share/oshi");
        }
        PathBuf::from("./oshi-data")
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("oshi.toml")
    }
    /// Default env file on bare metal. `OSHI_ENV_FILE` points elsewhere.
    pub fn env_file(&self) -> PathBuf {
        self.root.join(".env")
    }
    pub fn database(&self) -> PathBuf {
        self.root.join("oshi.db")
    }
    pub fn character_dir(&self) -> PathBuf {
        self.root.join("character")
    }
    pub fn personality(&self) -> PathBuf {
        self.character_dir().join("personality.md")
    }
    /// Novel mode locations (`<name>.toml` + background images).
    pub fn scenes_dir(&self) -> PathBuf {
        self.character_dir().join("scenes")
    }
    /// Places she knows, real or made up (`<id>.toml`).
    pub fn places_dir(&self) -> PathBuf {
        self.character_dir().join("places")
    }
    pub fn prompts_dir(&self) -> PathBuf {
        self.root.join("prompts")
    }
    /// User overrides for model profiles (`<id>.toml`).
    pub fn model_profiles_dir(&self) -> PathBuf {
        self.prompts_dir().join("models")
    }
    /// User overrides for engine prompt templates (`<name>.md`).
    pub fn engine_prompts_dir(&self) -> PathBuf {
        self.prompts_dir().join("engine")
    }
    pub fn memory_dir(&self) -> PathBuf {
        self.root.join("memory")
    }
    pub fn short_memory(&self) -> PathBuf {
        self.memory_dir().join("short.md")
    }
    pub fn user_profiles_dir(&self) -> PathBuf {
        self.memory_dir().join("users")
    }
    pub fn user_profile(&self, user: &UserId) -> PathBuf {
        self.user_profiles_dir().join(format!("{user}.md"))
    }
    pub fn stances_file(&self) -> PathBuf {
        self.memory_dir().join("stances.json")
    }
    pub fn modules_dir(&self) -> PathBuf {
        self.root.join("modules")
    }
    pub fn module_dir(&self, id: &str, version: &str) -> PathBuf {
        self.modules_dir().join(id).join(version)
    }
    pub fn backups_dir(&self) -> PathBuf {
        self.root.join("backups")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }
    /// Debug mode entries, a database of its own so a large debug log
    /// never grows `oshi.db`.
    pub fn debug_db(&self) -> PathBuf {
        self.logs_dir().join("debug.db")
    }
    pub fn run_dir(&self) -> PathBuf {
        self.root.join("run")
    }
    /// Marker written by the updater before switching binaries.
    pub fn update_marker(&self) -> PathBuf {
        self.run_dir().join("update.json")
    }
    /// Owner key used by the local CLI. Created by `oshi init`, mode 0600.
    pub fn cli_key(&self) -> PathBuf {
        self.root.join("cli.key")
    }
    /// One-time code that lets the first visitor create the owner login.
    /// Present only while no login exists.
    pub fn setup_code(&self) -> PathBuf {
        self.run_dir().join("setup-code")
    }
    /// Uploaded photos, voice messages and album pictures, one file per media id.
    pub fn media_dir(&self) -> PathBuf {
        self.root.join("media")
    }
    pub fn media_file(&self, id: &MediaId) -> PathBuf {
        self.media_dir().join(id.to_string())
    }
    /// Her avatars, one directory each: `<id>/info.json` and `<id>/files/`.
    pub fn avatars_dir(&self) -> PathBuf {
        self.root.join("avatars")
    }
    /// Runtimes the browser loads to draw avatars (Cubism Core, Spine,
    /// the Cubism 2 runtime), fetched or uploaded by the owner. Never shipped.
    pub fn runtimes_dir(&self) -> PathBuf {
        self.root.join("runtimes")
    }
    /// Before 0.16: Live2D models and Cubism Core. Copied to
    /// [`Self::avatars_dir`] and [`Self::runtimes_dir`] on start, removed
    /// on a later start with no update pending.
    pub fn live2d_dir(&self) -> PathBuf {
        self.root.join("live2d")
    }

    /// Creates every directory the engine writes to.
    pub fn ensure(&self) -> std::io::Result<()> {
        for d in [
            self.root.clone(),
            self.character_dir(),
            self.scenes_dir(),
            self.places_dir(),
            self.model_profiles_dir(),
            self.engine_prompts_dir(),
            self.memory_dir(),
            self.user_profiles_dir(),
            self.modules_dir(),
            self.backups_dir(),
            self.logs_dir(),
            self.run_dir(),
            self.media_dir(),
            self.avatars_dir(),
            self.runtimes_dir(),
        ] {
            std::fs::create_dir_all(d)?;
        }
        // Keys, settings and chats live here: only the engine's user may
        // look inside. Best effort, the directory may belong to someone else.
        let _ = make_private(&self.root, true);
        Ok(())
    }
}

/// Sets `path` to 0700 (directories) or 0600 (files). Does nothing off Unix.
pub fn make_private(path: &Path, dir: bool) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if dir { 0o700 } else { 0o600 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = (path, dir);
    Ok(())
}

/// Writes a file atomically, readable only by the owner (0600 on unix):
/// a new temp file in the same directory, fsync, rename. A crash never
/// leaves the file half written.
pub fn write_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    // Two writers in one process each get their own temp file.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.tmp-{}-{n}", std::process::id()));
    // A leftover from a crash may have other permissions; start fresh.
    let _ = std::fs::remove_file(&tmp);
    let write = || {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(contents)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}
