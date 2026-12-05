//! Backups taken before an engine update, and restoring them.
//!
//! Layout of one backup, `<backups>/<yyyymmddTHHMMSSZ>-<label>-v<version>/`:
//!
//! ```text
//! manifest.json        version, created_at, label, files
//! bin/oshi             the binary that was running
//! oshi.db              database snapshot
//! oshi.toml
//! character/ memory/ prompts/
//! live2d/              while the models of before 0.16 are not moved yet
//! modules/<id>/state.json, settings.json
//! ```

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use oshi_core::paths::DataPaths;
use oshi_core::{Error, Result};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::fsutil::{copy_dir, copy_file_atomic, dir_size, remove_path, replace_dir, set_mode};

/// File at the root of every backup directory.
pub const BACKUP_MANIFEST: &str = "manifest.json";

/// Data directories copied into every backup that has them. `live2d` is
/// there only until the avatars of before 0.16 are moved, and a rollback to
/// 0.15 needs it. `avatars` and `runtimes` are left out: models run to
/// hundreds of megabytes, an update never changes them, and a rollback
/// leaves them in place.
const DATA_DIRS: [&str; 4] = ["character", "memory", "prompts", "live2d"];
/// Per-module files copied into every backup.
const MODULE_FILES: [&str; 2] = ["state.json", "settings.json"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Backup {
    pub path: PathBuf,
    pub version: Version,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupInfo {
    pub path: PathBuf,
    pub label: String,
    pub version: Version,
    pub created_at: DateTime<Utc>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupManifest {
    version: Version,
    created_at: DateTime<Utc>,
    label: String,
    #[serde(default)]
    files: Vec<String>,
}

fn clean_label(label: &str) -> String {
    let s: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "backup".into() } else { s }
}

fn data_dir_path(paths: &DataPaths, name: &str) -> PathBuf {
    match name {
        "character" => paths.character_dir(),
        "memory" => paths.memory_dir(),
        "live2d" => paths.live2d_dir(),
        _ => paths.prompts_dir(),
    }
}

fn rel_string(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

pub(crate) fn create(
    paths: &DataPaths,
    current: &Version,
    now: DateTime<Utc>,
    label: &str,
    exe: &Path,
    db_snapshot: Option<&Path>,
) -> Result<Backup> {
    let root = paths.backups_dir();
    fs::create_dir_all(&root)?;
    set_mode(&root, 0o700)?;
    let label = clean_label(label);
    let base = format!("{}-{label}-v{current}", now.format("%Y%m%dT%H%M%SZ"));
    let mut name = base.clone();
    let mut n = 2;
    while root.join(&name).exists() {
        name = format!("{base}-{n}");
        n += 1;
    }
    let partial = root.join(format!(".{name}.partial"));
    remove_path(&partial)?;
    fs::create_dir_all(&partial)?;
    set_mode(&partial, 0o700)?;
    let r = fill(paths, &partial, current, now, &label, exe, db_snapshot);
    if let Err(e) = r {
        let _ = fs::remove_dir_all(&partial);
        return Err(e.context("backup"));
    }
    let dir = root.join(&name);
    fs::rename(&partial, &dir)?;
    tracing::info!(path = %dir.display(), "backup written");
    Ok(Backup {
        path: dir,
        version: current.clone(),
        created_at: now,
    })
}

fn fill(
    paths: &DataPaths,
    out: &Path,
    current: &Version,
    now: DateTime<Utc>,
    label: &str,
    exe: &Path,
    db_snapshot: Option<&Path>,
) -> Result<()> {
    let mut files: Vec<String> = Vec::new();

    let exe_name = exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "oshi".into());
    fs::create_dir_all(out.join("bin"))?;
    fs::copy(exe, out.join("bin").join(&exe_name))
        .map_err(|e| Error::from(e).context(exe.display()))?;
    files.push(format!("bin/{exe_name}"));

    let db = paths.database();
    match db_snapshot {
        Some(snap) => {
            fs::copy(snap, out.join("oshi.db"))
                .map_err(|e| Error::from(e).context(snap.display()))?;
            files.push("oshi.db".into());
        }
        None if db.exists() => {
            // A live database may have pages only in the WAL; keep both.
            fs::copy(&db, out.join("oshi.db"))?;
            files.push("oshi.db".into());
            let wal = sidecar(&db, "-wal");
            if wal.exists() {
                fs::copy(&wal, out.join("oshi.db-wal"))?;
                files.push("oshi.db-wal".into());
            }
        }
        None => {}
    }

    let cfg = paths.config_file();
    if cfg.exists() {
        fs::copy(&cfg, out.join("oshi.toml"))?;
        files.push("oshi.toml".into());
    }

    for name in DATA_DIRS {
        let src = data_dir_path(paths, name);
        if src.is_dir() {
            for f in copy_dir(&src, &out.join(name), &|_| false)? {
                files.push(format!("{name}/{}", rel_string(&f)));
            }
        }
    }

    if let Ok(rd) = fs::read_dir(paths.modules_dir()) {
        for entry in rd.flatten() {
            let id = entry.file_name().to_string_lossy().into_owned();
            if id.starts_with('.') || !entry.path().is_dir() {
                continue;
            }
            for f in MODULE_FILES {
                let src = entry.path().join(f);
                if src.is_file() {
                    let dst = out.join("modules").join(&id);
                    fs::create_dir_all(&dst)?;
                    fs::copy(&src, dst.join(f))?;
                    files.push(format!("modules/{id}/{f}"));
                }
            }
        }
    }

    let manifest = BackupManifest {
        version: current.clone(),
        created_at: now,
        label: label.to_string(),
        files,
    };
    let raw = serde_json::to_vec_pretty(&manifest)?;
    fs::write(out.join(BACKUP_MANIFEST), raw)?;
    Ok(())
}

fn sidecar(db: &Path, suffix: &str) -> PathBuf {
    let mut s = db.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn read_manifest(dir: &Path) -> Result<BackupManifest> {
    let p = dir.join(BACKUP_MANIFEST);
    let raw = fs::read(&p)
        .map_err(|e| Error::from(e).context(format!("{} is not a backup", dir.display())))?;
    serde_json::from_slice(&raw).map_err(|e| Error::invalid(format!("{}: {e}", p.display())))
}

pub(crate) fn list(paths: &DataPaths) -> Result<Vec<BackupInfo>> {
    let rd = match fs::read_dir(paths.backups_dir()) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') || !path.is_dir() {
            continue;
        }
        match read_manifest(&path) {
            Ok(m) => out.push(BackupInfo {
                size_bytes: dir_size(&path),
                path,
                label: m.label,
                version: m.version,
                created_at: m.created_at,
            }),
            Err(e) => tracing::debug!(error = %e, "skipping directory in backups"),
        }
    }
    out.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.path.cmp(&a.path))
    });
    Ok(out)
}

pub(crate) fn prune(paths: &DataPaths, keep: usize, protect: Option<&Path>) -> Result<()> {
    let protect = protect.map(|p| p.canonicalize().unwrap_or_else(|_| p.to_path_buf()));
    for b in list(paths)?.into_iter().skip(keep) {
        let canon = b.path.canonicalize().unwrap_or_else(|_| b.path.clone());
        if protect.as_ref() == Some(&canon) {
            continue;
        }
        fs::remove_dir_all(&b.path)?;
        tracing::info!(path = %b.path.display(), "old backup removed");
    }
    if let Ok(rd) = fs::read_dir(paths.backups_dir()) {
        for entry in rd.flatten() {
            let n = entry.file_name().to_string_lossy().into_owned();
            if n.starts_with('.') && n.ends_with(".partial") {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    Ok(())
}

fn is_running_binary(exe: &Path) -> bool {
    match (
        std::env::current_exe().and_then(|p| p.canonicalize()),
        exe.canonicalize(),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn backup_binary(dir: &Path, exe: &Path) -> Option<PathBuf> {
    let bin = dir.join("bin");
    let mut names: Vec<String> = Vec::new();
    if let Some(n) = exe.file_name() {
        names.push(n.to_string_lossy().into_owned());
    }
    names.push("oshi".into());
    names.push("oshi.exe".into());
    names.into_iter().map(|n| bin.join(n)).find(|p| p.is_file())
}

/// Restores every part present in the backup. Each part is attempted even
/// when an earlier one fails; the error lists what could not be restored.
pub(crate) fn restore(paths: &DataPaths, backup: &Path, exe: &Path) -> Result<()> {
    let manifest = read_manifest(backup)?;
    let mut failed: Vec<String> = Vec::new();
    let mut note = |what: &str, r: Result<()>| {
        if let Err(e) = r {
            tracing::error!(part = what, error = %e, "restore failed");
            failed.push(format!("{what}: {e}"));
        }
    };

    if let Some(bin) = backup_binary(backup, exe) {
        let r = if is_running_binary(exe) {
            self_replace::self_replace(&bin)
                .map_err(|e| Error::backend(format!("replace running binary: {e}")))
        } else {
            // It must run, even from a backup copied without its modes.
            copy_file_atomic(&bin, exe).and_then(|_| set_mode(exe, 0o755))
        };
        note("binary", r);
    }

    let db_src = backup.join("oshi.db");
    if db_src.is_file() {
        let db = paths.database();
        let r = (|| -> Result<()> {
            remove_path(&sidecar(&db, "-wal"))?;
            remove_path(&sidecar(&db, "-shm"))?;
            copy_file_atomic(&db_src, &db)?;
            let wal_src = backup.join("oshi.db-wal");
            if wal_src.is_file() {
                copy_file_atomic(&wal_src, &sidecar(&db, "-wal"))?;
            }
            Ok(())
        })();
        note("database", r);
    }

    let cfg_src = backup.join("oshi.toml");
    if cfg_src.is_file() {
        note(
            "oshi.toml",
            copy_file_atomic(&cfg_src, &paths.config_file()),
        );
    }

    for name in DATA_DIRS {
        let src = backup.join(name);
        if !src.is_dir() {
            continue;
        }
        let r = (|| -> Result<()> {
            let tmp = paths
                .root
                .join(format!(".restore-{name}-{}", std::process::id()));
            remove_path(&tmp)?;
            copy_dir(&src, &tmp, &|_| false)?;
            let r = replace_dir(&tmp, &data_dir_path(paths, name));
            if r.is_err() {
                let _ = remove_path(&tmp);
            }
            r
        })();
        note(name, r);
    }

    if let Ok(rd) = fs::read_dir(backup.join("modules")) {
        for entry in rd.flatten() {
            let id = entry.file_name().to_string_lossy().into_owned();
            for f in MODULE_FILES {
                let src = entry.path().join(f);
                if src.is_file() {
                    let dst = paths.modules_dir().join(&id).join(f);
                    note(&format!("modules/{id}/{f}"), copy_file_atomic(&src, &dst));
                }
            }
        }
    }

    if failed.is_empty() {
        tracing::info!(backup = %backup.display(), version = %manifest.version, "backup restored");
        Ok(())
    } else {
        Err(Error::backend(format!(
            "restore incomplete: {}",
            failed.join("; ")
        )))
    }
}
