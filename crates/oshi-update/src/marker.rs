//! `run/update.json`: written before the binary swap so the launcher knows
//! a new version is on trial and which backup restores the old one.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use oshi_core::{Error, Result};
use semver::Version;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerState {
    /// New binary in place, health not confirmed yet.
    Pending,
    /// New version reported healthy.
    Committed,
    /// Health check failed and the backup was restored.
    RolledBack,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateMarker {
    pub from: Version,
    pub to: Version,
    /// Backup directory that restores `from`.
    pub backup: PathBuf,
    pub state: MarkerState,
    pub started_at: DateTime<Utc>,
}

impl UpdateMarker {
    pub fn pending(from: Version, to: Version, backup: PathBuf, at: DateTime<Utc>) -> Self {
        Self {
            from,
            to,
            backup,
            state: MarkerState::Pending,
            started_at: at,
        }
    }
}

pub(crate) fn read(path: &Path) -> Option<UpdateMarker> {
    let raw = std::fs::read(path).ok()?;
    match serde_json::from_slice(&raw) {
        Ok(m) => Some(m),
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "unreadable update marker ignored");
            None
        }
    }
}

pub(crate) fn write(path: &Path, m: &UpdateMarker) -> Result<()> {
    let raw = serde_json::to_vec_pretty(m)?;
    oshi_core::paths::write_atomic(path, &raw).map_err(|e| Error::from(e).context(path.display()))
}

pub(crate) fn clear(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
