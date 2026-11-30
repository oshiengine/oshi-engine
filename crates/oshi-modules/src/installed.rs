//! What is installed, and where it lives on disk.
//!
//! ```text
//! <modules>/<id>/state.json      InstalledModule
//! <modules>/<id>/settings.json   settings (0600)
//! <modules>/<id>/data/           module data, kept across updates
//! <modules>/<id>/<version>/      unpacked release (current and previous)
//! <modules>/.staging/            downloads in progress
//! ```

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use oshi_core::paths::DataPaths;
use oshi_core::{Error, Result};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::compat::StoreStatus;
use crate::manifest::Manifest;
use crate::registry::StoreModule;

pub const STATE_FILE: &str = "state.json";
pub const SETTINGS_FILE: &str = "settings.json";
pub const DATA_DIR: &str = "data";
pub const STAGING_DIR: &str = ".staging";

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct InstalledModule {
    pub id: String,
    pub current: Version,
    pub previous: Option<Version>,
    pub enabled: bool,
    pub source: Source,
    pub installed_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_error: Option<String>,
    /// Set while the module waits for a release that runs on the core.
    /// A held module is disabled until an update check finds one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<Hold>,
}

/// Why a module is disabled: it has no release for this core yet.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    /// Core version the module waits for a release for.
    pub core: Version,
    pub since: DateTime<Utc>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    /// Installed from a store index.
    Store { registry: String },
    /// Installed from a local directory. With `link` it runs in place.
    Path { path: PathBuf, link: bool },
}

impl Source {
    pub fn is_link(&self) -> bool {
        matches!(self, Source::Path { link: true, .. })
    }
}

/// An installed module as the API and UI see it.
#[derive(Serialize, Clone, Debug)]
pub struct ModuleInfo {
    pub installed: InstalledModule,
    pub manifest: Manifest,
    pub running: bool,
    /// `held`, `disabled`, `stopped`, `error`, `broken`, or the last
    /// supervisor status: `starting`, `running`, `crashed`, `failed`,
    /// `rolled_back`.
    pub status: String,
    /// Required settings that still need a value.
    pub missing_settings: Vec<String>,
    /// Store releases seen from this core. Filled by
    /// `ModuleManager::list_with_store` for store installs only.
    pub store: Option<StoreStatus>,
}

/// An enabled module's web UI part.
#[derive(Serialize, Clone, Debug)]
pub struct UiPart {
    pub module: String,
    /// `chat`, `novel`, `settings`, or the module id for other parts.
    pub part: String,
    /// `/`, `/novel`, `/settings` or `/<module id>`.
    pub route: String,
    /// May be served at the root of its own domain.
    pub standalone: bool,
    /// Directory served as the part's root (the one holding `index`).
    #[serde(skip)]
    pub root: PathBuf,
    /// The part's `index.html`, served for paths that are not files.
    #[serde(skip)]
    pub index: PathBuf,
}

/// A store module with what this engine would install.
#[derive(Serialize, Clone, Debug)]
pub struct StoreEntry {
    pub module: StoreModule,
    pub installed: Option<Version>,
    /// Newest release that fits this engine and machine.
    pub latest: Option<Version>,
    pub compatible: bool,
}

/// `<modules>/<id>`
pub fn module_root(paths: &DataPaths, id: &str) -> PathBuf {
    paths.modules_dir().join(id)
}

/// `<modules>/<id>/data`, the directory a module may write to.
pub fn data_dir(paths: &DataPaths, id: &str) -> PathBuf {
    module_root(paths, id).join(DATA_DIR)
}

pub fn settings_path(paths: &DataPaths, id: &str) -> PathBuf {
    module_root(paths, id).join(SETTINGS_FILE)
}

pub fn state_path(paths: &DataPaths, id: &str) -> PathBuf {
    module_root(paths, id).join(STATE_FILE)
}

/// Log file the supervisor appends module output to.
pub fn log_path(paths: &DataPaths, id: &str) -> PathBuf {
    paths.logs_dir().join(format!("module-{id}.log"))
}

impl InstalledModule {
    /// Directory the current version runs from.
    pub fn dir(&self, paths: &DataPaths) -> PathBuf {
        match &self.source {
            Source::Path { path, link: true } => path.clone(),
            _ => paths.module_dir(&self.id, &self.current.to_string()),
        }
    }
}

pub fn load_state(paths: &DataPaths, id: &str) -> Result<Option<InstalledModule>> {
    let p = state_path(paths, id);
    match std::fs::read(&p) {
        Ok(raw) => serde_json::from_slice(&raw)
            .map(Some)
            .map_err(|e| Error::invalid(format!("{}: {e}", p.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::from(e).context(p.display())),
    }
}

pub fn save_state(paths: &DataPaths, st: &InstalledModule) -> Result<()> {
    let p = state_path(paths, &st.id);
    let raw = serde_json::to_vec_pretty(st)?;
    oshi_core::paths::write_atomic(&p, &raw).map_err(|e| Error::from(e).context(p.display()))
}

/// Stored settings object, `{}` when there is none.
pub fn load_settings(paths: &DataPaths, id: &str) -> Result<Value> {
    let p = settings_path(paths, id);
    match std::fs::read(&p) {
        Ok(raw) => {
            let v: Value = serde_json::from_slice(&raw)
                .map_err(|e| Error::invalid(format!("{}: {e}", p.display())))?;
            Ok(if v.is_object() {
                v
            } else {
                Value::Object(Default::default())
            })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Object(Default::default())),
        Err(e) => Err(Error::from(e).context(p.display())),
    }
}

pub fn save_settings(paths: &DataPaths, id: &str, v: &Value) -> Result<()> {
    let p = settings_path(paths, id);
    let raw = serde_json::to_vec_pretty(v)?;
    oshi_core::paths::write_atomic(&p, &raw).map_err(|e| Error::from(e).context(p.display()))
}

/// Ids with a `state.json`, sorted.
pub fn installed_ids(paths: &DataPaths) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(paths.modules_dir()) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .filter(|n| crate::manifest::valid_id(n))
        .filter(|n| state_path(paths, n).is_file())
        .collect();
    ids.sort();
    ids
}

/// Version directories present for a module.
pub fn version_dirs(paths: &DataPaths, id: &str) -> Vec<(Version, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(module_root(paths, id)) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let v = Version::parse(e.file_name().to_str()?).ok()?;
            Some((v, e.path()))
        })
        .collect()
}
