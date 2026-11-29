//! Checksums, downloads and safe extraction of `.tar.gz` archives.
//! Shared by the engine updater and the module installer.

use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Component, Path, PathBuf};

use oshi_core::{Error, Result};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::fsutil::set_mode;

/// Upper bound on the unpacked size of one archive.
pub const MAX_UNPACKED_BYTES: u64 = 4 << 30;
/// Upper bound on the number of entries in one archive.
pub const MAX_ENTRIES: usize = 200_000;

/// Hex sha256 of a byte slice.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Hex sha256 of a file, read in chunks.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = File::open(path).map_err(|e| Error::from(e).context(path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Compares two hex digests, ignoring case and surrounding whitespace.
pub fn checksum_eq(expected: &str, actual: &str) -> bool {
    let a = expected.trim();
    let b = actual.trim();
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

/// True for a 64 character hex string.
pub fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Streams `url` into `dest` and returns the sha256 of what was written.
/// Fails on a non-2xx status or when the body exceeds `max_bytes`.
/// A partial file is removed on error.
pub async fn download(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    max_bytes: u64,
) -> Result<String> {
    let r = download_inner(client, url, dest, max_bytes).await;
    if r.is_err() {
        let _ = tokio::fs::remove_file(dest).await;
    }
    r
}

async fn download_inner(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    max_bytes: u64,
) -> Result<String> {
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| Error::unavailable(format!("GET {url}: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::unavailable(format!("GET {url}: HTTP {status}")));
    }
    if resp.content_length().is_some_and(|n| n > max_bytes) {
        return Err(Error::invalid(format!(
            "{url} is larger than {max_bytes} bytes"
        )));
    }
    if let Some(dir) = dest.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let mut file = tokio::fs::File::create(dest).await?;
    let mut h = Sha256::new();
    let mut total: u64 = 0;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| Error::unavailable(format!("GET {url}: {e}")))?
    {
        total += chunk.len() as u64;
        if total > max_bytes {
            return Err(Error::invalid(format!(
                "{url} is larger than {max_bytes} bytes"
            )));
        }
        h.update(&chunk);
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    file.sync_all().await?;
    Ok(hex::encode(h.finalize()))
}

/// Copies a local file to `dest` and returns its sha256.
pub fn copy_hashed(src: &Path, dest: &Path) -> Result<String> {
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::copy(src, dest).map_err(|e| Error::from(e).context(src.display()))?;
    sha256_file(dest)
}

/// Fetches a small text document (checksum files, indexes).
pub async fn fetch_text(client: &reqwest::Client, url: &str, max_bytes: usize) -> Result<String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| Error::unavailable(format!("GET {url}: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::unavailable(format!("GET {url}: HTTP {status}")));
    }
    let body = resp
        .bytes()
        .await
        .map_err(|e| Error::unavailable(format!("GET {url}: {e}")))?;
    if body.len() > max_bytes {
        return Err(Error::invalid(format!(
            "{url} is larger than {max_bytes} bytes"
        )));
    }
    String::from_utf8(body.to_vec()).map_err(|_| Error::invalid(format!("{url} is not UTF-8 text")))
}

/// Unpacks a `.tar.gz` file into `dest`. See [`extract_tar`].
pub fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<()> {
    let f = File::open(archive).map_err(|e| Error::from(e).context(archive.display()))?;
    let gz = flate2::read::GzDecoder::new(BufReader::new(f));
    extract_tar(gz, dest)
}

/// Unpacks a tar stream into `dest`, which must be missing or empty.
///
/// Rejected: absolute paths, `..` components, device files, hard links
/// outside the archive, symlinks that are absolute or climb out of `dest`.
/// Hard links are written as copies. Symlinks are created after all
/// files, so no file is ever written through a link. Permission bits are
/// kept without setuid, setgid and sticky bits.
pub fn extract_tar<R: Read>(reader: R, dest: &Path) -> Result<()> {
    if dest.exists() && fs::read_dir(dest)?.next().is_some() {
        return Err(Error::conflict(format!("{} is not empty", dest.display())));
    }
    fs::create_dir_all(dest)?;
    let root = dest.canonicalize()?;
    let mut ar = tar::Archive::new(reader);
    let mut links: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut total: u64 = 0;
    let mut count = 0usize;
    let bad = |e: io::Error| Error::invalid(format!("archive: {e}"));
    for entry in ar.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        count += 1;
        if count > MAX_ENTRIES {
            return Err(Error::invalid("archive has too many entries"));
        }
        let raw = entry.path().map_err(bad)?.into_owned();
        let Some(rel) = clean_relative(&raw)? else {
            continue;
        };
        let dst = root.join(&rel);
        let kind = entry.header().entry_type();
        match kind {
            tar::EntryType::Directory => {
                fs::create_dir_all(&dst)?;
            }
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                total = total.saturating_add(entry.size());
                if total > MAX_UNPACKED_BYTES {
                    return Err(Error::invalid(
                        "archive unpacks to more than the size limit",
                    ));
                }
                prepare_file_slot(&dst)?;
                let mut out = File::create(&dst)?;
                io::copy(&mut entry, &mut out).map_err(bad)?;
                drop(out);
                let mode = entry.header().mode().unwrap_or(0o644);
                set_mode(&dst, (mode & 0o755) | 0o600)?;
            }
            tar::EntryType::Link => {
                let target = entry
                    .link_name()
                    .map_err(bad)?
                    .ok_or_else(|| {
                        Error::invalid(format!("hard link {} has no target", raw.display()))
                    })?
                    .into_owned();
                let Some(src_rel) = clean_relative(&target)? else {
                    return Err(Error::invalid(format!(
                        "hard link {} has an empty target",
                        raw.display()
                    )));
                };
                let src = root.join(src_rel);
                let meta = fs::symlink_metadata(&src).map_err(|_| {
                    Error::invalid(format!(
                        "hard link {} points outside the archive",
                        raw.display()
                    ))
                })?;
                if !meta.is_file() {
                    return Err(Error::invalid(format!(
                        "hard link {} does not point to a file",
                        raw.display()
                    )));
                }
                total = total.saturating_add(meta.len());
                if total > MAX_UNPACKED_BYTES {
                    return Err(Error::invalid(
                        "archive unpacks to more than the size limit",
                    ));
                }
                prepare_file_slot(&dst)?;
                fs::copy(&src, &dst)?;
            }
            tar::EntryType::Symlink => {
                let target = entry
                    .link_name()
                    .map_err(bad)?
                    .ok_or_else(|| {
                        Error::invalid(format!("symlink {} has no target", raw.display()))
                    })?
                    .into_owned();
                check_symlink(&rel, &target)?;
                links.push((rel, target));
            }
            tar::EntryType::XGlobalHeader
            | tar::EntryType::XHeader
            | tar::EntryType::GNULongName
            | tar::EntryType::GNULongLink => {}
            other => {
                return Err(Error::invalid(format!(
                    "archive entry {} has unsupported type {other:?}",
                    raw.display()
                )));
            }
        }
    }
    for (rel, target) in links {
        no_symlink_ancestors(&root, &rel)?;
        let dst = root.join(&rel);
        if fs::symlink_metadata(&dst).is_ok() {
            return Err(Error::invalid(format!(
                "symlink {} replaces an existing entry",
                rel.display()
            )));
        }
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p)?;
        }
        make_symlink(&target, &dst)?;
    }
    Ok(())
}

/// Turns an archive path into a plain relative path. `Ok(None)` for the
/// archive root (`.` or empty).
pub fn clean_relative(p: &Path) -> Result<Option<PathBuf>> {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(Error::invalid(format!(
                    "archive path {} contains `..`",
                    p.display()
                )));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(Error::invalid(format!(
                    "archive path {} is absolute",
                    p.display()
                )));
            }
        }
    }
    Ok(if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    })
}

/// A symlink target must be relative, use `..` only as a leading run and
/// never climb above the archive root.
fn check_symlink(rel: &Path, target: &Path) -> Result<()> {
    let mut ups = 0usize;
    let mut seen_normal = false;
    let mut any = false;
    for c in target.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir if !seen_normal => {
                ups += 1;
                any = true;
            }
            Component::Normal(_) => {
                seen_normal = true;
                any = true;
            }
            _ => {
                return Err(Error::invalid(format!(
                    "symlink {} -> {} leaves the archive",
                    rel.display(),
                    target.display()
                )));
            }
        }
    }
    let depth = rel.components().count().saturating_sub(1);
    if !any || ups > depth {
        return Err(Error::invalid(format!(
            "symlink {} -> {} leaves the archive",
            rel.display(),
            target.display()
        )));
    }
    Ok(())
}

fn no_symlink_ancestors(root: &Path, rel: &Path) -> Result<()> {
    let mut cur = root.to_path_buf();
    let comps: Vec<_> = rel.components().collect();
    for c in comps.iter().take(comps.len().saturating_sub(1)) {
        cur.push(c);
        if let Ok(m) = fs::symlink_metadata(&cur)
            && m.file_type().is_symlink()
        {
            return Err(Error::invalid(format!(
                "{} goes through a symlink",
                rel.display()
            )));
        }
    }
    Ok(())
}

fn prepare_file_slot(dst: &Path) -> Result<()> {
    if let Some(p) = dst.parent() {
        fs::create_dir_all(p)?;
    }
    if let Ok(m) = fs::symlink_metadata(dst) {
        if m.is_dir() {
            return Err(Error::invalid(format!(
                "{} is both a directory and a file",
                dst.display()
            )));
        }
        fs::remove_file(dst)?;
    }
    Ok(())
}

#[cfg(unix)]
fn make_symlink(target: &Path, dst: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, dst)?;
    Ok(())
}

#[cfg(not(unix))]
fn make_symlink(target: &Path, dst: &Path) -> Result<()> {
    tracing::warn!(link = %dst.display(), target = %target.display(), "symlinks are not supported here, skipped");
    Ok(())
}
