//! Small filesystem helpers shared by the updater and the module installer.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use oshi_core::{Error, Result};

/// Sets unix permission bits. No-op elsewhere.
#[cfg(unix)]
pub fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

/// Sets unix permission bits. No-op elsewhere.
#[cfg(not(unix))]
pub fn set_mode(_path: &Path, _mode: u32) -> Result<()> {
    Ok(())
}

fn tmp_sibling(path: &Path, tag: &str) -> PathBuf {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    dir.join(format!(".{name}.{tag}-{}", std::process::id()))
}

/// Writes a file readable only by the owner (0600 on unix), atomically.
pub fn write_private(path: &Path, contents: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let tmp = tmp_sibling(path, "tmp");
    let _ = fs::remove_file(&tmp);
    {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(contents)?;
        f.sync_all()?;
    }
    set_mode(&tmp, 0o600)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}

/// Copies a file next to `dst` and renames it into place. Permission bits
/// are copied from `src`.
pub fn copy_file_atomic(src: &Path, dst: &Path) -> Result<()> {
    if let Some(dir) = dst.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = tmp_sibling(dst, "copy");
    let _ = fs::remove_file(&tmp);
    fs::copy(src, &tmp).map_err(|e| Error::from(e).context(src.display()))?;
    if let Ok(f) = fs::File::open(&tmp) {
        let _ = f.sync_all();
    }
    fs::rename(&tmp, dst).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}

/// Copies a directory tree. `skip` gets paths relative to `src` and
/// returns true for entries to leave out. Symlinks inside the tree are
/// recreated as symlinks on unix and skipped elsewhere. Returns the
/// relative paths of the copied files.
pub fn copy_dir(src: &Path, dst: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    copy_dir_inner(src, dst, Path::new(""), skip, &mut files)?;
    Ok(files)
}

fn copy_dir_inner(
    src: &Path,
    dst: &Path,
    rel: &Path,
    skip: &dyn Fn(&Path) -> bool,
    files: &mut Vec<PathBuf>,
) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src).map_err(|e| Error::from(e).context(src.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        let r = rel.join(&name);
        if skip(&r) {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            copy_symlink(&from, &to)?;
        } else if ft.is_dir() {
            copy_dir_inner(&from, &to, &r, skip, files)?;
        } else if ft.is_file() {
            fs::copy(&from, &to).map_err(|e| Error::from(e).context(from.display()))?;
            files.push(r);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copy_symlink(from: &Path, to: &Path) -> Result<()> {
    let target = fs::read_link(from)?;
    let _ = fs::remove_file(to);
    std::os::unix::fs::symlink(target, to)?;
    Ok(())
}

#[cfg(not(unix))]
fn copy_symlink(from: &Path, _to: &Path) -> Result<()> {
    tracing::debug!(path = %from.display(), "symlink skipped");
    Ok(())
}

/// Total size in bytes of the regular files under `path`.
pub fn dir_size(path: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0;
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            total += dir_size(&entry.path());
        } else if ft.is_file() {
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    total
}

/// Replaces directory `target` with `staged` using renames, so `target`
/// is never half written. When `target` is a symlink the directory it
/// points to is replaced and the link is kept.
pub fn replace_dir(staged: &Path, target: &Path) -> Result<()> {
    let target = match fs::symlink_metadata(target) {
        Ok(m) if m.file_type().is_symlink() => target.canonicalize()?,
        _ => target.to_path_buf(),
    };
    if let Some(p) = target.parent() {
        fs::create_dir_all(p)?;
    }
    let old = tmp_sibling(&target, "old");
    if old.exists() {
        fs::remove_dir_all(&old)?;
    }
    let had_old = target.exists();
    if had_old {
        fs::rename(&target, &old)?;
    }
    if let Err(e) = fs::rename(staged, &target) {
        if had_old {
            let _ = fs::rename(&old, &target);
        }
        return Err(e.into());
    }
    if had_old {
        let _ = fs::remove_dir_all(&old);
    }
    Ok(())
}

/// Removes a file or directory tree. Missing paths are fine.
pub fn remove_path(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path)?,
        Ok(_) => fs::remove_file(path)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}
