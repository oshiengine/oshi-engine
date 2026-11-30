//! Live2D for novel mode: the model store, file access for the browser
//! renderer, Cubism Core, and the `act` tool.
//!
//! A model is uploaded as one zip (Cubism 3 or later: `*.model3.json`, the
//! `.moc3`, textures, motions, expressions, physics). It is unpacked to
//! `<data>/live2d/models/<id>/files/`, rooted at the directory of the
//! `model3.json`, with `info.json` next to it. Entries that leave the
//! archive (`..`, absolute paths, links) reject the upload; files of other
//! types are skipped and listed.
//!
//! Cubism Core is proprietary and never shipped. The owner fetches it once
//! from the official URL (or uploads it); it is kept in
//! `<data>/live2d/core/` and served same-origin.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};

use chrono::{DateTime, Utc};
use oshi_core::feature;
use oshi_core::paths::write_atomic;
use oshi_core::rng::stable_hash;
use oshi_core::text::{is_slug, slugify, truncate_chars};
use oshi_core::tool::{ToolOwner, ToolSpec};
use oshi_core::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::Engine;

/// File name of Cubism Core in `<data>/live2d/core/`.
pub const CORE_FILE: &str = "live2dcubismcore.min.js";
const CORE_INFO: &str = "core.json";
/// License that applies to Cubism Core.
pub const CORE_LICENSE_URL: &str =
    "https://www.live2d.com/eula/live2d-proprietary-software-license-agreement_en.html";
const CORE_MAX_BYTES: usize = 8 << 20;
const MAX_ENTRIES: usize = 4000;
const ALLOWED_EXT: &[&str] = &[
    "json", "moc3", "png", "jpg", "jpeg", "webp", "wav", "mp3", "ogg", "m4a",
];
/// Junk that archivers add; skipped without a note.
const JUNK: &[&str] = &["__MACOSX", ".DS_Store", "Thumbs.db", "desktop.ini"];
/// Motions and expressions listed in the `act` tool at most.
const MAX_IN_TOOL: usize = 40;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MotionGroup {
    pub group: String,
    pub count: usize,
    /// Length of each motion from its `Meta.Duration`, when given.
    pub durations_ms: Vec<Option<u64>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Live2dModel {
    pub id: String,
    pub name: String,
    /// Path of the `.model3.json` inside the model files.
    pub model_file: String,
    pub motions: Vec<MotionGroup>,
    pub expressions: Vec<String>,
    /// What a motion or expression looks like, for her: keys are an
    /// expression name, a motion group or `<group>:<index>`.
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
    /// Unpacked size in bytes.
    pub size: u64,
    pub files: usize,
    /// Archive entries that were left out (other file types, outside the model).
    #[serde(default)]
    pub skipped: Vec<String>,
    pub created_at: DateTime<Utc>,
}

impl Live2dModel {
    fn group(&self, name: &str) -> Option<&MotionGroup> {
        self.motions.iter().find(|g| g.group == name)
    }

    /// `<group>:<index>` for a motion name from the tool, with its length.
    /// A bare group picks one of its motions from `seed`.
    pub fn resolve_motion(&self, m: &str, seed: u64) -> Option<(String, Option<u64>)> {
        let (group, index) = match m.rsplit_once(':') {
            Some((g, i)) if i.parse::<usize>().is_ok() => (g, i.parse::<usize>().ok()),
            _ => (m, None),
        };
        let g = self.group(group)?;
        if g.count == 0 {
            return None;
        }
        let i = match index {
            Some(i) if i < g.count => i,
            Some(_) => return None,
            None => (seed % g.count as u64) as usize,
        };
        Some((
            format!("{}:{i}", g.group),
            g.durations_ms.get(i).copied().flatten(),
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreInfo {
    pub size: u64,
    pub sha256: String,
    pub installed_at: DateTime<Utc>,
    /// Where it was downloaded from; `None` when uploaded.
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CoreStatus {
    pub installed: bool,
    #[serde(flatten)]
    pub info: Option<CoreInfo>,
    /// Where the browser loads it from.
    pub url: &'static str,
    /// The URL `POST /v1/live2d/core/fetch` uses.
    pub fetch_url: String,
    pub license_url: &'static str,
}

/// A checked `act` call.
#[derive(Debug, Clone, Default)]
pub(crate) struct Act {
    /// `<group>:<index>`.
    pub motion: Option<String>,
    pub expression: Option<String>,
    pub duration_ms: Option<u64>,
}

/// `GET /v1/live2d/active`.
#[derive(Debug, Clone, Serialize)]
pub struct ActiveModel {
    pub model: Live2dModel,
    /// Signed URL of the `.model3.json`; relative paths inside it resolve
    /// against the same base.
    pub url: String,
    pub base_url: String,
    pub expires_at: DateTime<Utc>,
    pub scale: f32,
    pub idle_motion_group: String,
    pub emotion_expressions: BTreeMap<String, String>,
}

/// One archive path made safe: `None` for directories and junk.
fn clean_entry(raw: &str) -> Result<Option<String>> {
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

fn ext_of(path: &str) -> String {
    path.rsplit('/')
        .next()
        .and_then(|f| f.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// A path from `model3.json`, relative to it.
fn reference(r: &str) -> String {
    r.replace('\\', "/").trim_start_matches("./").to_string()
}

struct Unpacked {
    model_file: String,
    motions: Vec<MotionGroup>,
    expressions: Vec<String>,
    size: u64,
    files: usize,
    skipped: Vec<String>,
}

/// Unpacks a model zip into `dest` and reads its `model3.json`.
fn unpack(bytes: &[u8], max: u64, dest: &Path) -> Result<Unpacked> {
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

    let depth = |p: &str| p.matches('/').count();
    let models: Vec<&String> = entries
        .iter()
        .map(|(_, p)| p)
        .filter(|p| p.to_ascii_lowercase().ends_with(".model3.json"))
        .collect();
    let Some(min) = models.iter().map(|p| depth(p)).min() else {
        let cubism2 = entries.iter().any(|(_, p)| {
            let l = p.to_ascii_lowercase();
            l.ends_with(".model.json") || l.ends_with(".moc")
        });
        return Err(Error::invalid(if cubism2 {
            "this is a Cubism 2 model (.model.json, .moc); only Cubism 3 and later (.model3.json, .moc3) are supported"
        } else {
            "no .model3.json in the archive"
        }));
    };
    let top: Vec<&&String> = models.iter().filter(|p| depth(p) == min).collect();
    if top.len() > 1 {
        return Err(Error::invalid(
            "the archive holds more than one .model3.json at the same level; upload one model per zip",
        ));
    }
    let model_path = (*top[0]).clone();
    let root = match model_path.rfind('/') {
        Some(i) => model_path[..=i].to_string(),
        None => String::new(),
    };
    let model_file = model_path[root.len()..].to_string();

    std::fs::create_dir_all(dest)?;
    let mut total: u64 = 0;
    let mut kept: BTreeSet<String> = BTreeSet::new();
    let mut skipped = Vec::new();
    for (i, path) in &entries {
        let Some(rel) = path.strip_prefix(&root) else {
            skipped.push(path.clone());
            continue;
        };
        if !ALLOWED_EXT.contains(&ext_of(rel).as_str()) {
            skipped.push(path.clone());
            continue;
        }
        let mut f = zip
            .by_index(*i)
            .map_err(|e| Error::invalid(format!("zip entry `{path}`: {e}")))?;
        if total.saturating_add(f.size()) > max {
            return Err(too_big(max));
        }
        let out = dest.join(rel);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut w = std::fs::File::create(&out)?;
        let left = max - total;
        let n = std::io::copy(&mut (&mut f).take(left + 1), &mut w)
            .map_err(|e| Error::invalid(format!("zip entry `{path}`: {e}")))?;
        total += n;
        if total > max {
            return Err(too_big(max));
        }
        kept.insert(rel.to_string());
    }

    let raw = std::fs::read_to_string(dest.join(&model_file))
        .map_err(|e| Error::invalid(format!("{model_file}: {e}")))?;
    let v: Value =
        serde_json::from_str(&raw).map_err(|e| Error::invalid(format!("{model_file}: {e}")))?;
    let refs = &v["FileReferences"];
    let mut missing: Vec<String> = Vec::new();
    let need = |r: &str, missing: &mut Vec<String>| {
        let r = reference(r);
        if !kept.contains(&r) {
            missing.push(r);
        }
    };
    match refs["Moc"].as_str() {
        Some(m) => need(m, &mut missing),
        None => {
            return Err(Error::invalid(format!(
                "{model_file} names no .moc3 (FileReferences.Moc)"
            )));
        }
    }
    let textures: Vec<&str> = refs["Textures"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if textures.is_empty() {
        return Err(Error::invalid(format!("{model_file} names no textures")));
    }
    for t in &textures {
        need(t, &mut missing);
    }
    for key in ["Physics", "Pose", "UserData", "DisplayInfo"] {
        if let Some(p) = refs[key].as_str() {
            need(p, &mut missing);
        }
    }
    let mut expressions = Vec::new();
    for e in refs["Expressions"].as_array().into_iter().flatten() {
        let (Some(name), Some(file)) = (e["Name"].as_str(), e["File"].as_str()) else {
            continue;
        };
        need(file, &mut missing);
        if !name.trim().is_empty() && !expressions.iter().any(|x| x == name) {
            expressions.push(name.to_string());
        }
    }
    let mut motions = Vec::new();
    if let Some(groups) = refs["Motions"].as_object() {
        for (group, list) in groups {
            let list = list.as_array().cloned().unwrap_or_default();
            let mut durations_ms = Vec::new();
            for m in &list {
                let Some(file) = m["File"].as_str() else {
                    durations_ms.push(None);
                    continue;
                };
                need(file, &mut missing);
                let dur = std::fs::read_to_string(dest.join(reference(file)))
                    .ok()
                    .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                    .and_then(|j| j["Meta"]["Duration"].as_f64())
                    .filter(|d| d.is_finite() && *d >= 0.0)
                    .map(|d| (d * 1000.0).round() as u64);
                durations_ms.push(dur);
            }
            if !group.trim().is_empty() && !list.is_empty() {
                motions.push(MotionGroup {
                    group: group.clone(),
                    count: list.len(),
                    durations_ms,
                });
            }
        }
    }
    if !missing.is_empty() {
        missing.truncate(5);
        return Err(Error::invalid(format!(
            "{model_file} refers to files that are not in the archive: {}",
            missing.join(", ")
        )));
    }
    Ok(Unpacked {
        model_file,
        motions,
        expressions,
        size: total,
        files: kept.len(),
        skipped,
    })
}

fn too_big(max: u64) -> Error {
    Error::invalid(format!(
        "the model is larger than {} MB unpacked (live2d.max_model_mb)",
        max >> 20
    ))
}

/// Content type of a model file.
pub fn mime_of(path: &str) -> &'static str {
    match ext_of(path).as_str() {
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        _ => "application/octet-stream",
    }
}

/// A path inside a model, made of plain components only.
fn safe_rel(rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\\') || rel.contains('\0') {
        return None;
    }
    let p = PathBuf::from(rel);
    p.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then_some(p)
}

fn looks_like_core(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(64 << 10)];
    std::str::from_utf8(bytes).is_ok()
        && head
            .windows(b"Live2DCubismCore".len())
            .any(|w| w == b"Live2DCubismCore")
}

impl Engine {
    /// Tells every client to fetch `GET /v1/live2d/active` again.
    pub(crate) fn live2d_changed(&self) {
        let model = self.config().live2d.active_model().map(str::to_string);
        self.inner.bus.publish(
            oshi_core::event::Audience::All,
            oshi_core::event::EngineEvent::Live2dChanged { model },
        );
    }

    fn model_dir(&self, id: &str) -> PathBuf {
        self.inner.paths.live2d_models_dir().join(id)
    }

    fn read_model(&self, id: &str) -> Option<Live2dModel> {
        if !is_slug(id) {
            return None;
        }
        let raw = std::fs::read_to_string(self.model_dir(id).join("info.json")).ok()?;
        serde_json::from_str(&raw).ok()
    }

    /// Uploaded models, oldest first.
    pub fn live2d_models(&self) -> Vec<Live2dModel> {
        let mut out: Vec<Live2dModel> = std::fs::read_dir(self.inner.paths.live2d_models_dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| self.read_model(e.file_name().to_str()?))
            .collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        out
    }

    pub fn live2d_model(&self, id: &str) -> Option<Live2dModel> {
        self.read_model(id)
    }

    /// The model set in `live2d.model`, when it exists.
    pub fn live2d_active(&self) -> Option<Live2dModel> {
        let cfg = self.config();
        self.read_model(cfg.live2d.active_model()?)
    }

    /// Largest model upload, from `live2d.max_model_mb`.
    pub fn live2d_max_bytes(&self) -> u64 {
        self.config().live2d.max_model_mb.max(1) << 20
    }

    /// Unpacks and stores a model zip. `name` defaults to the model file name.
    pub async fn live2d_upload(&self, bytes: Vec<u8>, name: Option<&str>) -> Result<Live2dModel> {
        let max = self.live2d_max_bytes();
        let dir = self.inner.paths.live2d_models_dir();
        std::fs::create_dir_all(&dir)?;
        let partial = dir.join(format!(".upload-{}", oshi_core::ids::MediaId::new()));
        let files = partial.join("files");
        let p = files.clone();
        let res = tokio::task::spawn_blocking(move || unpack(&bytes, max, &p))
            .await
            .map_err(|e| Error::internal(format!("unpack task: {e}")));
        let up = match res {
            Ok(Ok(u)) => u,
            Ok(Err(e)) | Err(e) => {
                let _ = std::fs::remove_dir_all(&partial);
                return Err(e);
            }
        };
        let stem = up
            .model_file
            .rsplit('/')
            .next()
            .unwrap_or("model")
            .trim_end_matches(".model3.json")
            .to_string();
        let name = name
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| truncate_chars(n, 80))
            .unwrap_or(stem);
        let base = slugify(&name).unwrap_or_else(|| "model".into());
        let mut id = base.clone();
        let mut n = 2;
        while self.model_dir(&id).exists() {
            let suffix = format!("-{n}");
            id = format!("{}{suffix}", &base[..base.len().min(40 - suffix.len())]);
            n += 1;
        }
        let model = Live2dModel {
            id: id.clone(),
            name,
            model_file: up.model_file,
            motions: up.motions,
            expressions: up.expressions,
            notes: BTreeMap::new(),
            size: up.size,
            files: up.files,
            skipped: up.skipped,
            created_at: self.now(),
        };
        let r = (|| -> Result<()> {
            write_atomic(
                &partial.join("info.json"),
                serde_json::to_string_pretty(&model)?.as_bytes(),
            )?;
            std::fs::rename(&partial, self.model_dir(&id))?;
            Ok(())
        })();
        if let Err(e) = r {
            let _ = std::fs::remove_dir_all(&partial);
            return Err(e);
        }
        tracing::info!(model = %id, files = model.files, "live2d model added");
        // `live2d.model` may already name it.
        if self.config().live2d.active_model() == Some(id.as_str()) {
            self.live2d_changed();
        }
        Ok(model)
    }

    /// Renames a model or replaces its notes.
    pub async fn live2d_update(
        &self,
        id: &str,
        name: Option<String>,
        notes: Option<BTreeMap<String, String>>,
    ) -> Result<Live2dModel> {
        let mut m = self
            .read_model(id)
            .ok_or_else(|| Error::not_found(format!("live2d model {id}")))?;
        if let Some(n) = name {
            let n = n.trim();
            if n.is_empty() {
                return Err(Error::invalid("the name is empty"));
            }
            m.name = truncate_chars(n, 80);
        }
        if let Some(notes) = notes {
            let mut clean = BTreeMap::new();
            for (k, v) in notes {
                let v = v.trim();
                if v.is_empty() {
                    continue;
                }
                if !m.expressions.contains(&k) && m.resolve_motion(&k, 0).is_none() {
                    return Err(Error::invalid(format!(
                        "`{k}` is neither an expression nor a motion of this model"
                    )));
                }
                clean.insert(k, truncate_chars(v, 120));
            }
            m.notes = clean;
        }
        write_atomic(
            &self.model_dir(id).join("info.json"),
            serde_json::to_string_pretty(&m)?.as_bytes(),
        )?;
        if self.config().live2d.active_model() == Some(id) {
            self.live2d_changed();
        }
        Ok(m)
    }

    /// Deletes a model. When it was the active one, `live2d.model` is
    /// cleared unless it comes from env.
    pub async fn live2d_delete(&self, id: &str) -> Result<bool> {
        if self.read_model(id).is_none() {
            return Ok(false);
        }
        std::fs::remove_dir_all(self.model_dir(id))?;
        let mut cfg = self.config();
        if cfg.live2d.active_model() == Some(id) {
            cfg.live2d.model = None;
            if let Err(e) = self.apply_config(cfg).await {
                tracing::warn!(error = %e, "could not clear live2d.model");
            }
        }
        Ok(true)
    }

    /// The active model with a signed URL for its files.
    pub async fn live2d_active_view(&self) -> Result<Option<ActiveModel>> {
        let Some(model) = self.live2d_active() else {
            return Ok(None);
        };
        let (token, expires_at) = self
            .sign_file(crate::signing::FileKind::Live2d, &model.id)
            .await?;
        let base_url = format!("/v1/live2d/files/{token}/");
        let cfg = self.config().live2d;
        Ok(Some(ActiveModel {
            url: format!("{base_url}{}", model.model_file),
            base_url,
            expires_at,
            model,
            scale: cfg.scale,
            idle_motion_group: cfg.idle_motion_group,
            emotion_expressions: cfg.emotion_expressions,
        }))
    }

    /// A file of a model, for the signed URL route.
    pub async fn live2d_file(&self, id: &str, rel: &str) -> Result<(Vec<u8>, &'static str)> {
        let nf = || Error::not_found("no such file");
        if !is_slug(id) {
            return Err(nf());
        }
        let rel = safe_rel(rel).ok_or_else(nf)?;
        let root = self.model_dir(id).join("files");
        let path = root.join(&rel);
        // Nothing in a model directory is a link, but check anyway.
        let real = path.canonicalize().map_err(|_| nf())?;
        let real_root = root.canonicalize().map_err(|_| nf())?;
        if !real.starts_with(&real_root) || !real.is_file() {
            return Err(nf());
        }
        let bytes = tokio::fs::read(&real).await.map_err(|_| nf())?;
        Ok((bytes, mime_of(&rel.to_string_lossy())))
    }

    // ---- Cubism Core --------------------------------------------------------

    pub fn live2d_core_status(&self) -> CoreStatus {
        let dir = self.inner.paths.live2d_core_dir();
        let info: Option<CoreInfo> = std::fs::read_to_string(dir.join(CORE_INFO))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .filter(|_| dir.join(CORE_FILE).is_file());
        CoreStatus {
            installed: info.is_some(),
            info,
            url: "/v1/live2d/core.js",
            fetch_url: self.config().live2d.core_url,
            license_url: CORE_LICENSE_URL,
        }
    }

    /// Stores Cubism Core after checking it looks like the real file.
    pub async fn live2d_core_install(
        &self,
        bytes: Vec<u8>,
        source_url: Option<String>,
    ) -> Result<CoreStatus> {
        if bytes.is_empty() || bytes.len() > CORE_MAX_BYTES {
            return Err(Error::invalid(format!(
                "Cubism Core must be between 1 byte and {} MB",
                CORE_MAX_BYTES >> 20
            )));
        }
        if !looks_like_core(&bytes) {
            return Err(Error::invalid(
                "this does not look like live2dcubismcore.min.js",
            ));
        }
        let info = CoreInfo {
            size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(&bytes)),
            installed_at: self.now(),
            source_url,
        };
        let dir = self.inner.paths.live2d_core_dir();
        write_atomic(&dir.join(CORE_FILE), &bytes)?;
        write_atomic(
            &dir.join(CORE_INFO),
            serde_json::to_string_pretty(&info)?.as_bytes(),
        )?;
        tracing::info!(size = info.size, "cubism core installed");
        self.live2d_changed();
        Ok(self.live2d_core_status())
    }

    /// Downloads Cubism Core from `live2d.core_url`.
    pub async fn live2d_core_fetch(&self) -> Result<CoreStatus> {
        let url = self.config().live2d.core_url.trim().to_string();
        if url.is_empty() {
            return Err(Error::config("live2d.core_url is empty"));
        }
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .map_err(Error::backend)?;
        let resp = client
            .get(&url)
            .send()
            .await
            .map_err(|e| Error::unavailable(format!("{url}: {e}")))?;
        if !resp.status().is_success() {
            return Err(Error::unavailable(format!("{url}: HTTP {}", resp.status())));
        }
        if resp
            .content_length()
            .is_some_and(|n| n as usize > CORE_MAX_BYTES)
        {
            return Err(Error::invalid(format!("{url} is too large")));
        }
        // Read in chunks: a server may not say the length up front.
        let mut resp = resp;
        let mut bytes = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| Error::unavailable(format!("{url}: {e}")))?
        {
            if bytes.len() + chunk.len() > CORE_MAX_BYTES {
                return Err(Error::invalid(format!("{url} is too large")));
            }
            bytes.extend_from_slice(&chunk);
        }
        self.live2d_core_install(bytes, Some(url)).await
    }

    pub async fn live2d_core_bytes(&self) -> Result<Vec<u8>> {
        let path = self.inner.paths.live2d_core_dir().join(CORE_FILE);
        tokio::fs::read(&path)
            .await
            .map_err(|_| Error::not_found("Cubism Core is not installed"))
    }

    pub async fn live2d_core_remove(&self) -> Result<bool> {
        let dir = self.inner.paths.live2d_core_dir();
        let existed = dir.join(CORE_FILE).is_file();
        for f in [CORE_FILE, CORE_INFO] {
            match std::fs::remove_file(dir.join(f)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        if existed {
            self.live2d_changed();
        }
        Ok(existed)
    }

    // ---- the act tool -------------------------------------------------------

    /// `act` with the motions and expressions of the active model.
    pub(crate) fn act_tool(&self) -> Option<ToolSpec> {
        let model = self.live2d_active()?;
        let idle = self.config().live2d.idle_motion_group;
        let note = |k: &str| {
            model
                .notes
                .get(k)
                .map(|n| format!("{k} ({n})"))
                .unwrap_or_else(|| k.to_string())
        };
        let mut motions: Vec<String> = Vec::new();
        for g in model.motions.iter().filter(|g| g.group != idle) {
            motions.push(g.group.clone());
            for i in 0..g.count {
                let k = format!("{}:{i}", g.group);
                if model.notes.contains_key(&k) {
                    motions.push(k);
                }
            }
        }
        motions.truncate(MAX_IN_TOOL);
        let mut expressions = model.expressions.clone();
        expressions.truncate(MAX_IN_TOOL);
        if motions.is_empty() && expressions.is_empty() {
            return None;
        }
        let mut props = serde_json::Map::new();
        let mut desc = String::from(
            "Show what you do with your body or face while you speak, now and then when it fits. One motion, one expression, or both.",
        );
        if !motions.is_empty() {
            let list: Vec<String> = motions.iter().map(|m| note(m)).collect();
            desc.push_str(&format!(" Motions: {}.", list.join(", ")));
            props.insert(
                "motion".into(),
                json!({"type": "string", "enum": motions, "description": "A motion group, or group:number for one motion"}),
            );
        }
        if !expressions.is_empty() {
            let list: Vec<String> = expressions.iter().map(|e| note(e)).collect();
            desc.push_str(&format!(" Expressions: {}.", list.join(", ")));
            props.insert(
                "expression".into(),
                json!({"type": "string", "enum": expressions, "description": "Facial expression"}),
            );
        }
        Some(ToolSpec {
            name: crate::tools::ACT.into(),
            description: desc,
            parameters: json!({"type": "object", "properties": props}),
            owner: ToolOwner::Engine,
            feature: Some(feature::LIVE2D.into()),
        })
    }

    /// Actions she typed with motion or expression names, like
    /// `*exp_01, TapBody*`, become an `act` and leave the text. Other
    /// actions (`*laughs*`) stay as they are.
    pub(crate) fn act_from_text(&self, text: &str, seed: &str) -> (String, Option<Act>) {
        let Some(model) = self.live2d_active() else {
            return (text.to_string(), None);
        };
        let names = |part: &str| -> Option<(Option<String>, Option<String>)> {
            let (mut motion, mut expression) = (None, None);
            let mut any = false;
            for w in part
                .split(|c: char| c == ',' || c == '+' || c == '/' || c.is_whitespace())
                .map(|w| w.trim_matches(|c: char| c == '`' || c == '"' || c == '.'))
                .filter(|w| !w.is_empty())
            {
                if model.expressions.iter().any(|e| e == w) {
                    expression = Some(w.to_string());
                } else if model.resolve_motion(w, 0).is_some() {
                    motion = Some(w.to_string());
                } else {
                    return None;
                }
                any = true;
            }
            any.then_some((motion, expression))
        };
        let mut out = String::with_capacity(text.len());
        let mut found: Option<(Option<String>, Option<String>)> = None;
        let mut rest = text;
        while let Some(start) = rest.find('*') {
            let Some(len) = rest[start + 1..].find('*') else {
                break;
            };
            let inner = &rest[start + 1..start + 1 + len];
            out.push_str(&rest[..start]);
            match names(inner) {
                Some(n) => {
                    let f = found.get_or_insert((None, None));
                    f.0 = n.0.or(f.0.take());
                    f.1 = n.1.or(f.1.take());
                }
                None => out.push_str(&rest[start..start + len + 2]),
            }
            rest = &rest[start + len + 2..];
        }
        out.push_str(rest);
        let Some((motion, expression)) = found else {
            return (text.to_string(), None);
        };
        let text = out.split_whitespace().collect::<Vec<_>>().join(" ");
        let args = json!({ "motion": motion, "expression": expression });
        (text, self.act_args(&args, seed).ok())
    }

    /// Checks an `act` call. The error is the text she gets back.
    pub(crate) fn act_args(&self, args: &Value, seed: &str) -> std::result::Result<Act, String> {
        let Some(model) = self.live2d_active() else {
            return Err("You cannot do that here.".into());
        };
        let s = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        let (mut motion, mut duration) = (None, None);
        if let Some(m) = s("motion") {
            match model.resolve_motion(&m, stable_hash(&[seed.as_bytes()])) {
                Some((m, d)) => {
                    motion = Some(m);
                    duration = d;
                }
                None => return Err(format!("There is no motion called `{m}`.")),
            }
        }
        let expression = match s("expression") {
            Some(e) if model.expressions.contains(&e) => Some(e),
            Some(e) => return Err(format!("There is no expression called `{e}`.")),
            None => None,
        };
        if motion.is_none() && expression.is_none() {
            return Err("Pick a motion or an expression.".into());
        }
        Ok(Act {
            motion,
            expression,
            duration_ms: duration,
        })
    }
}
