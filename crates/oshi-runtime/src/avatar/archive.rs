//! Reading an avatar upload: a zip of files as an extractor wrote them.
//!
//! Every entry is checked (no `..`, absolute paths, drive letters or
//! links; at most [`MAX_ENTRIES`]; no encryption; the unpacked size is
//! limited) and recognised by its content, since game extractors name
//! files after Unity assets: `ch0001.skel.bytes`, `ch0001.atlas.txt`,
//! `model.moc3.bytes`. Those suffixes are stripped. What is not an image,
//! a model, a skeleton, an atlas, a motion or a sound is skipped and listed.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};

use oshi_core::text::truncate_chars;
use oshi_core::{Error, Result};
use serde_json::Value;

pub(crate) const MAX_ENTRIES: usize = 4000;
/// Junk that archivers add; skipped without a note.
const JUNK: &[&str] = &["__MACOSX", ".DS_Store", "Thumbs.db", "desktop.ini"];
/// Suffixes Unity extractors add to text and binary assets.
const UNITY_SUFFIXES: &[&str] = &[".bytes", ".txt", ".asset", ".prefab"];

/// What a file is, from its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Sniffed {
    Image,
    Audio,
    /// Live2D Cubism 3+: `.model3.json`.
    Model3,
    /// Live2D Cubism 3+ motion, expression, physics and other JSON.
    Motion3,
    Expression3,
    /// Live2D Cubism 2: `.model.json`.
    Model2,
    Moc3,
    Moc2,
    /// Cubism 2 motion (`.mtn`) and expression (`.exp.json` counts as Json).
    Mtn,
    /// Spine skeleton as JSON, with the version it names.
    SpineJson(String),
    /// Spine binary skeleton, with the version in its header.
    SpineBinary(String),
    /// Spine texture atlas.
    Atlas,
    /// Any other JSON (physics, pose, display info).
    Json,
}

/// The upload, unpacked into a directory.
pub(crate) struct Staged {
    /// Stored path (suffixes stripped, extension from the content) and kind.
    pub files: BTreeMap<String, Sniffed>,
    /// Entries left out, by their name in the archive.
    pub skipped: Vec<String>,
}

/// One archive path made safe: `None` for directories and junk.
pub(crate) fn clean_entry(raw: &str) -> Result<Option<String>> {
    let n = raw.replace('\\', "/");
    let escapes = n.contains('\0')
        || n.starts_with('/')
        || n.as_bytes().get(1) == Some(&b':')
        || n.split('/').any(|c| c == "..");
    if escapes {
        return Err(Error::invalid(format!(
            "zip entry `{}` points outside the archive",
            truncate_chars(raw, 120)
        )));
    }
    let parts: Vec<&str> = n
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    if parts.is_empty()
        || parts
            .iter()
            .any(|p| JUNK.contains(p) || p.starts_with("._"))
    {
        return Ok(None);
    }
    Ok(Some(parts.join("/")))
}

pub(crate) fn ext_of(path: &str) -> String {
    path.rsplit('/')
        .next()
        .and_then(|f| f.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// `x.skel.bytes` -> `x.skel`, `x.atlas.txt` -> `x.atlas`. Applied while a
/// suffix is left, so `x.atlas.txt.bytes` works too.
pub(crate) fn strip_unity(path: &str) -> String {
    let mut p = path.to_string();
    loop {
        let lower = p.to_ascii_lowercase();
        let Some(s) = UNITY_SUFFIXES.iter().find(|s| lower.ends_with(*s)) else {
            return p;
        };
        let file_len = p.rsplit('/').next().map(str::len).unwrap_or(0);
        if file_len <= s.len() {
            return p;
        }
        p.truncate(p.len() - s.len());
    }
}

/// A path inside an avatar, made of plain components only.
pub(crate) fn safe_rel(rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\\') || rel.contains('\0') {
        return None;
    }
    let p = PathBuf::from(rel);
    p.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then_some(p)
}

fn too_big(max: u64) -> Error {
    Error::invalid(format!(
        "the avatar is larger than {} MB unpacked (avatar.max_model_mb)",
        max >> 20
    ))
}

/// A version string like `3.8.99` or `4.2.43`.
pub(crate) fn looks_like_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    (2..=4).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit()))
        && matches!(parts[0], "2" | "3" | "4" | "5")
}

/// A Spine varint as written by `writeInt(value, true)`.
fn varint(b: &[u8], pos: &mut usize) -> Option<u32> {
    let mut out: u32 = 0;
    for shift in [0, 7, 14, 21, 28] {
        let byte = *b.get(*pos)?;
        *pos += 1;
        out |= ((byte & 0x7f) as u32) << shift;
        if byte & 0x80 == 0 {
            return Some(out);
        }
    }
    Some(out)
}

/// A Spine binary string: a varint of the byte count plus one, then UTF-8.
fn spine_string(b: &[u8], pos: &mut usize) -> Option<Option<String>> {
    let n = varint(b, pos)? as usize;
    if n == 0 {
        return Some(None);
    }
    let len = n - 1;
    let s = b.get(*pos..*pos + len)?;
    *pos += len;
    Some(Some(std::str::from_utf8(s).ok()?.to_string()))
}

/// The version in a binary skeleton header. Spine 3.x writes the hash and
/// the version as strings; 4.x writes an 8 byte hash, then the version.
pub(crate) fn spine_binary_version(b: &[u8]) -> Option<String> {
    let v4 = {
        let mut pos = 8;
        spine_string(b, &mut pos).flatten()
    };
    if let Some(v) = v4.filter(|v| looks_like_version(v) && v.starts_with('4')) {
        return Some(v);
    }
    let mut pos = 0;
    let _hash = spine_string(b, &mut pos)?;
    let v = spine_string(b, &mut pos)??;
    (looks_like_version(&v) && v.starts_with('3')).then_some(v)
}

/// The version a JSON skeleton names in `skeleton.spine`.
pub(crate) fn spine_json_version(v: &Value) -> Option<String> {
    let sk = v.get("skeleton")?;
    v.get("bones")?.as_array()?;
    let ver = sk.get("spine")?.as_str()?.trim().to_string();
    looks_like_version(&ver).then_some(ver)
}

/// A Spine atlas: the first line is a page image, key: value lines follow.
fn looks_like_atlas(text: &str) -> bool {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(first) = lines.next() else {
        return false;
    };
    let page = first.to_ascii_lowercase();
    let image = [".png", ".jpg", ".jpeg", ".webp"]
        .iter()
        .any(|e| page.ends_with(e));
    let Some(second) = lines.next() else {
        return false;
    };
    let key = second.split(':').next().unwrap_or("").trim();
    image
        && second.contains(':')
        && ["size", "format", "filter", "repeat", "pma", "scale"].contains(&key)
}

/// What a file is, from its bytes and (for audio and Cubism 2) its name.
pub(crate) fn sniff(name: &str, b: &[u8]) -> Option<Sniffed> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n")
        || b.starts_with(&[0xff, 0xd8, 0xff])
        || (b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP")
    {
        return Some(Sniffed::Image);
    }
    if b.starts_with(b"MOC3") {
        return Some(Sniffed::Moc3);
    }
    let ext = ext_of(name);
    if ["wav", "mp3", "ogg", "m4a"].contains(&ext.as_str()) {
        return Some(Sniffed::Audio);
    }
    if ext == "moc" {
        return Some(Sniffed::Moc2);
    }
    if ext == "mtn" && std::str::from_utf8(b).is_ok() {
        return Some(Sniffed::Mtn);
    }
    let text = std::str::from_utf8(b)
        .ok()
        .map(|t| t.trim_start_matches('\u{feff}'));
    if let Some(t) = text {
        let trimmed = t.trim_start();
        if trimmed.starts_with('{') {
            let v: Value = serde_json::from_str(trimmed).ok()?;
            if let Some(ver) = spine_json_version(&v) {
                return Some(Sniffed::SpineJson(ver));
            }
            if v.get("FileReferences").is_some() && v.get("Version").is_some() {
                return Some(Sniffed::Model3);
            }
            if v.get("Meta").is_some() && v.get("Curves").is_some() {
                return Some(Sniffed::Motion3);
            }
            if v.get("Type").and_then(Value::as_str) == Some("Live2D Expression") {
                return Some(Sniffed::Expression3);
            }
            if v.get("model").and_then(Value::as_str).is_some() && v.get("textures").is_some() {
                return Some(Sniffed::Model2);
            }
            return Some(Sniffed::Json);
        }
        if looks_like_atlas(t) {
            return Some(Sniffed::Atlas);
        }
    }
    spine_binary_version(b).map(Sniffed::SpineBinary)
}

/// The stored name for a sniffed file: Unity suffixes stripped and the
/// extension its content calls for.
fn stored_name(stripped: &str, kind: &Sniffed) -> String {
    let lower = stripped.to_ascii_lowercase();
    let with = |want: &str| {
        if lower.ends_with(want) {
            stripped.to_string()
        } else {
            // `x.asset` holding a skeleton becomes `x.skel`.
            let stem = match stripped.rsplit_once('/') {
                Some((dir, file)) => format!("{dir}/{}", file.split('.').next().unwrap_or(file)),
                None => stripped.split('.').next().unwrap_or(stripped).to_string(),
            };
            format!("{stem}{want}")
        }
    };
    match kind {
        Sniffed::SpineBinary(_) => with(".skel"),
        Sniffed::Atlas => with(".atlas"),
        Sniffed::Moc3 => with(".moc3"),
        Sniffed::Model3 => with(".model3.json"),
        Sniffed::Motion3 if !lower.ends_with(".json") => with(".motion3.json"),
        Sniffed::Expression3 if !lower.ends_with(".json") => with(".exp3.json"),
        Sniffed::SpineJson(_) | Sniffed::Json | Sniffed::Model2 if !lower.ends_with(".json") => {
            with(".json")
        }
        _ => stripped.to_string(),
    }
}

/// Unpacks a zip into `dest`, recognising every file.
pub(crate) fn stage(bytes: &[u8], max: u64, dest: &Path) -> Result<Staged> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| Error::invalid(format!("not a zip archive: {e}")))?;
    if zip.len() > MAX_ENTRIES {
        return Err(Error::invalid(format!(
            "the archive has more than {MAX_ENTRIES} entries"
        )));
    }
    let mut entries: Vec<(usize, String)> = Vec::new();
    for i in 0..zip.len() {
        let f = zip
            .by_index_raw(i)
            .map_err(|e| Error::invalid(format!("zip entry {i}: {e}")))?;
        let raw = f.name().map(|n| n.to_string()).unwrap_or_default();
        if f.is_symlink() {
            return Err(Error::invalid(format!(
                "zip entry `{}` is a link",
                truncate_chars(&raw, 120)
            )));
        }
        let Some(path) = clean_entry(&raw)? else {
            continue;
        };
        if f.is_dir() {
            continue;
        }
        if f.encrypted() {
            return Err(Error::invalid("encrypted archives are not supported"));
        }
        entries.push((i, path));
    }

    std::fs::create_dir_all(dest)?;
    let mut total: u64 = 0;
    let mut files = BTreeMap::new();
    let mut skipped = Vec::new();
    for (i, path) in &entries {
        let mut f = zip
            .by_index(*i)
            .map_err(|e| Error::invalid(format!("zip entry `{path}`: {e}")))?;
        if total.saturating_add(f.size()) > max {
            return Err(too_big(max));
        }
        let mut data = Vec::with_capacity(f.size().min(max - total) as usize);
        (&mut f)
            .take(max - total + 1)
            .read_to_end(&mut data)
            .map_err(|e| Error::invalid(format!("zip entry `{path}`: {e}")))?;
        total += data.len() as u64;
        if total > max {
            return Err(too_big(max));
        }
        let stripped = strip_unity(path);
        let kind = sniff(&stripped, &data);
        // A model file that is not one stops the upload with its name.
        let lower = stripped.to_ascii_lowercase();
        let bad_model = (lower.ends_with(".model3.json") && kind != Some(Sniffed::Model3))
            || (lower.ends_with(".model.json") && kind != Some(Sniffed::Model2));
        if bad_model {
            let what = if lower.ends_with(".model3.json") {
                "Live2D"
            } else {
                "Cubism 2"
            };
            return Err(Error::invalid(format!(
                "{}: not a valid {what} model file",
                truncate_chars(path, 120)
            )));
        }
        let Some(kind) = kind else {
            skipped.push(path.clone());
            continue;
        };
        let name = stored_name(&stripped, &kind);
        if files.contains_key(&name) || safe_rel(&name).is_none() {
            skipped.push(path.clone());
            continue;
        }
        let out = dest.join(&name);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&out, &data)?;
        files.insert(name, kind);
    }
    Ok(Staged { files, skipped })
}
