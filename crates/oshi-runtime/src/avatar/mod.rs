//! Her avatar in novel mode: a Live2D model, now one kind of avatar.
//!
//! An avatar is uploaded as one zip, as the extractor wrote it. It is
//! unpacked to `<data>/avatars/<id>/files/` with `info.json` next to it.
//! Entries that leave the archive (`..`, absolute paths, links) reject the
//! upload and nothing is left behind; files that are not part of a model
//! are skipped and listed.
//!
//! The browser draws the avatar with runtimes the owner fetches once
//! (`runtimes.rs`); the engine keeps the files, the names `act` offers,
//! and what the owner chose in the preview.

mod act;
pub(crate) mod archive;
mod live2d;
pub mod runtimes;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use oshi_core::Result;
use oshi_core::paths::write_atomic;
use oshi_core::text::{is_slug, slugify, truncate_chars};
use serde::{Deserialize, Serialize};

pub(crate) use act::Act;

use crate::Engine;

/// What draws an avatar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AvatarKind {
    /// Live2D Cubism 3 and later (`.model3.json`, `.moc3`).
    #[default]
    Live2d,
}

impl AvatarKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AvatarKind::Live2d => "live2d",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MotionGroup {
    pub group: String,
    pub count: usize,
    /// Length of each motion from its `Meta.Duration`, when given.
    pub durations_ms: Vec<Option<u64>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Avatar {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: AvatarKind,
    /// Live2D: path of the model file inside the avatar files.
    #[serde(default)]
    pub model_file: String,
    /// Live2D motion groups.
    #[serde(default)]
    pub motions: Vec<MotionGroup>,
    /// Live2D expressions.
    #[serde(default)]
    pub expressions: Vec<String>,
    /// Live2D hit areas from the model file.
    #[serde(default)]
    pub hit_areas: Vec<String>,
    /// What a motion or expression looks like, for her: keys are an
    /// expression name, a motion group or `<group>:<index>`.
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
    /// The idle motion group, when it is not `avatar.idle_motion_group`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<String>,
    /// Unpacked size in bytes.
    pub size: u64,
    pub files: usize,
    /// Archive entries that were left out.
    #[serde(default)]
    pub skipped: Vec<String>,
    pub created_at: DateTime<Utc>,
}

impl Avatar {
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

/// `GET /v1/avatars/active`.
#[derive(Debug, Clone, Serialize)]
pub struct ActiveAvatar {
    pub model: Avatar,
    /// Signed URL of the model file; relative paths inside it resolve
    /// against the same base.
    pub url: String,
    pub base_url: String,
    pub expires_at: DateTime<Utc>,
    pub scale: f32,
    pub idle_motion_group: String,
    pub emotion_expressions: BTreeMap<String, String>,
}

/// What `PATCH /v1/avatars/{id}` may change.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AvatarPatch {
    pub name: Option<String>,
    pub notes: Option<BTreeMap<String, String>>,
    /// Empty string: back to the default.
    pub idle: Option<String>,
}

/// Moves a directory, or copies it when a rename is not possible.
fn move_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let dest = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            move_dir(&e.path(), &dest)?;
        } else {
            std::fs::copy(e.path(), dest)?;
        }
    }
    std::fs::remove_dir_all(from)
}

/// Moves models and Cubism Core from `<data>/live2d/` (before 0.16) to
/// `avatars/` and `runtimes/`. What already exists at the new place wins.
pub(crate) fn migrate_dirs(paths: &oshi_core::paths::DataPaths) -> std::io::Result<usize> {
    let old = paths.live2d_dir();
    if !old.is_dir() {
        return Ok(0);
    }
    let mut moved = 0;
    if let Ok(list) = std::fs::read_dir(old.join("models")) {
        for e in list.flatten() {
            let dest = paths.avatars_dir().join(e.file_name());
            if e.path().is_dir() && !dest.exists() {
                std::fs::create_dir_all(paths.avatars_dir())?;
                move_dir(&e.path(), &dest)?;
                moved += 1;
            }
        }
    }
    let core = old.join("core");
    let new_core = paths.runtimes_dir().join("cubism-core");
    if core.join(runtimes::CORE_FILE).is_file() && !new_core.join(runtimes::CORE_FILE).exists() {
        std::fs::create_dir_all(&new_core)?;
        std::fs::copy(
            core.join(runtimes::CORE_FILE),
            new_core.join(runtimes::CORE_FILE),
        )?;
        if core.join("core.json").is_file() {
            std::fs::copy(core.join("core.json"), new_core.join("info.json"))?;
        }
        moved += 1;
    }
    // What is left is either moved or a duplicate of something newer.
    std::fs::remove_dir_all(&old)?;
    Ok(moved)
}

impl Engine {
    /// Tells every client to fetch `GET /v1/avatars/active` again. Older
    /// novel pages listen for `live2d_changed`, so that goes out too.
    pub(crate) fn avatar_changed(&self) {
        let model = self.config().avatar.active_model().map(str::to_string);
        let kind = self.avatar_active().map(|a| a.kind.as_str().to_string());
        let bus = &self.inner.bus;
        bus.publish(
            oshi_core::event::Audience::All,
            oshi_core::event::EngineEvent::AvatarChanged {
                model: model.clone(),
                kind,
            },
        );
        bus.publish(
            oshi_core::event::Audience::All,
            oshi_core::event::EngineEvent::Live2dChanged { model },
        );
    }

    fn avatar_dir(&self, id: &str) -> PathBuf {
        self.inner.paths.avatars_dir().join(id)
    }

    fn read_avatar(&self, id: &str) -> Option<Avatar> {
        if !is_slug(id) {
            return None;
        }
        let raw = std::fs::read_to_string(self.avatar_dir(id).join("info.json")).ok()?;
        serde_json::from_str(&raw).ok()
    }

    fn write_avatar(&self, a: &Avatar) -> Result<()> {
        write_atomic(
            &self.avatar_dir(&a.id).join("info.json"),
            serde_json::to_string_pretty(a)?.as_bytes(),
        )?;
        Ok(())
    }

    /// Uploaded avatars, oldest first.
    pub fn avatars(&self) -> Vec<Avatar> {
        let mut out: Vec<Avatar> = std::fs::read_dir(self.inner.paths.avatars_dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| self.read_avatar(e.file_name().to_str()?))
            .collect();
        out.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        out
    }

    pub fn avatar(&self, id: &str) -> Option<Avatar> {
        self.read_avatar(id)
    }

    /// The avatar set in `avatar.model`, when it exists.
    pub fn avatar_active(&self) -> Option<Avatar> {
        let cfg = self.config();
        self.read_avatar(cfg.avatar.active_model()?)
    }

    /// The idle motion group the client plays for `a`.
    pub(crate) fn avatar_idle(&self, a: &Avatar) -> String {
        a.idle
            .clone()
            .unwrap_or_else(|| self.config().avatar.idle_motion_group)
    }

    /// Largest upload, from `avatar.max_model_mb`.
    pub fn avatar_max_bytes(&self) -> u64 {
        self.config().avatar.max_model_mb.max(1) << 20
    }

    /// Unpacks and stores an avatar zip. `name` defaults to the model file name.
    pub async fn avatar_upload(&self, bytes: Vec<u8>, name: Option<&str>) -> Result<Avatar> {
        let max = self.avatar_max_bytes();
        let dir = self.inner.paths.avatars_dir();
        std::fs::create_dir_all(&dir)?;
        let partial = dir.join(format!(".upload-{}", oshi_core::ids::MediaId::new()));
        let p = partial.clone();
        let now = self.now();
        let res = tokio::task::spawn_blocking(move || unpack(&bytes, max, &p, now))
            .await
            .map_err(|e| oshi_core::Error::internal(format!("unpack task: {e}")));
        let mut avatar = match res {
            Ok(Ok(a)) => a,
            Ok(Err(e)) | Err(e) => {
                let _ = std::fs::remove_dir_all(&partial);
                return Err(e);
            }
        };
        let name = name
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| truncate_chars(n, 80))
            .unwrap_or_else(|| avatar.name.clone());
        let base = slugify(&name).unwrap_or_else(|| "avatar".into());
        let mut id = base.clone();
        let mut n = 2;
        while self.avatar_dir(&id).exists() {
            let suffix = format!("-{n}");
            id = format!("{}{suffix}", &base[..base.len().min(40 - suffix.len())]);
            n += 1;
        }
        avatar.id = id.clone();
        avatar.name = name;
        let r = (|| -> Result<()> {
            write_atomic(
                &partial.join("info.json"),
                serde_json::to_string_pretty(&avatar)?.as_bytes(),
            )?;
            std::fs::rename(&partial, self.avatar_dir(&id))?;
            Ok(())
        })();
        if let Err(e) = r {
            let _ = std::fs::remove_dir_all(&partial);
            return Err(e);
        }
        tracing::info!(avatar = %id, kind = avatar.kind.as_str(), files = avatar.files, "avatar added");
        // `avatar.model` may already name it.
        if self.config().avatar.active_model() == Some(id.as_str()) {
            self.avatar_changed();
        }
        Ok(avatar)
    }

    /// Changes the name, notes or choices of an avatar.
    pub async fn avatar_update(&self, id: &str, p: AvatarPatch) -> Result<Avatar> {
        let mut m = self
            .read_avatar(id)
            .ok_or_else(|| oshi_core::Error::not_found(format!("avatar {id}")))?;
        if let Some(n) = p.name {
            let n = n.trim();
            if n.is_empty() {
                return Err(oshi_core::Error::invalid("the name is empty"));
            }
            m.name = truncate_chars(n, 80);
        }
        if let Some(notes) = p.notes {
            let mut clean = BTreeMap::new();
            for (k, v) in notes {
                let v = v.trim();
                if v.is_empty() {
                    continue;
                }
                if !m.expressions.contains(&k) && m.resolve_motion(&k, 0).is_none() {
                    return Err(oshi_core::Error::invalid(format!(
                        "`{k}` is neither an expression nor a motion of this avatar"
                    )));
                }
                clean.insert(k, truncate_chars(v, 120));
            }
            m.notes = clean;
        }
        if let Some(idle) = p.idle {
            let idle = idle.trim();
            if idle.is_empty() {
                m.idle = None;
            } else if m.group(idle).is_some() {
                m.idle = Some(idle.to_string());
            } else {
                return Err(oshi_core::Error::invalid(format!(
                    "`{idle}` is not a motion group of this avatar"
                )));
            }
        }
        self.write_avatar(&m)?;
        if self.config().avatar.active_model() == Some(id) {
            self.avatar_changed();
        }
        Ok(m)
    }

    /// Deletes an avatar. When it was the active one, `avatar.model` is
    /// cleared unless it comes from env.
    pub async fn avatar_delete(&self, id: &str) -> Result<bool> {
        if self.read_avatar(id).is_none() {
            return Ok(false);
        }
        std::fs::remove_dir_all(self.avatar_dir(id))?;
        let mut cfg = self.config();
        if cfg.avatar.active_model() == Some(id) {
            cfg.avatar.model = None;
            if let Err(e) = self.apply_config(cfg).await {
                tracing::warn!(error = %e, "could not clear avatar.model");
            }
        }
        Ok(true)
    }

    /// The active avatar with a signed URL for its files, under `prefix`
    /// (`/v1/avatars/files/` or the old `/v1/live2d/files/`).
    pub async fn avatar_active_view(&self, prefix: &str) -> Result<Option<ActiveAvatar>> {
        let Some(model) = self.avatar_active() else {
            return Ok(None);
        };
        let (token, expires_at) = self
            .sign_file(crate::signing::FileKind::Avatar, &model.id)
            .await?;
        let base_url = format!("{prefix}{token}/");
        let cfg = self.config().avatar;
        Ok(Some(ActiveAvatar {
            url: format!("{base_url}{}", model.model_file),
            base_url,
            expires_at,
            idle_motion_group: self.avatar_idle(&model),
            model,
            scale: cfg.scale,
            emotion_expressions: cfg.emotion_expressions,
        }))
    }

    /// A file of an avatar, for the signed URL route.
    pub async fn avatar_file(&self, id: &str, rel: &str) -> Result<(Vec<u8>, &'static str)> {
        let nf = || oshi_core::Error::not_found("no such file");
        if !is_slug(id) {
            return Err(nf());
        }
        let rel = archive::safe_rel(rel).ok_or_else(nf)?;
        let root = self.avatar_dir(id).join("files");
        let path = root.join(&rel);
        // Nothing in an avatar directory is a link, but check anyway.
        let real = path.canonicalize().map_err(|_| nf())?;
        let real_root = root.canonicalize().map_err(|_| nf())?;
        if !real.starts_with(&real_root) || !real.is_file() {
            return Err(nf());
        }
        let bytes = tokio::fs::read(&real).await.map_err(|_| nf())?;
        Ok((bytes, mime_of(&rel.to_string_lossy())))
    }
}

/// Content type of an avatar file.
pub fn mime_of(path: &str) -> &'static str {
    match archive::ext_of(path).as_str() {
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "atlas" | "mtn" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Unpacks an upload into `partial/files` and reads what it is.
fn unpack(bytes: &[u8], max: u64, partial: &Path, now: DateTime<Utc>) -> Result<Avatar> {
    let stage = partial.join("stage");
    let mut staged = archive::stage(bytes, max, &stage)?;
    let Some(l2d) = live2d::find(&mut staged, &stage)? else {
        let cubism2 = staged.files.iter().any(|(p, k)| {
            matches!(k, archive::Sniffed::Model2 | archive::Sniffed::Moc2)
                || p.to_ascii_lowercase().ends_with(".model.json")
        });
        return Err(oshi_core::Error::invalid(if cubism2 {
            "this is a Cubism 2 model (.model.json, .moc); only Cubism 3 and later (.model3.json, .moc3) are supported"
        } else {
            "no .model3.json in the archive"
        }));
    };
    let (files, skipped) = keep_root(&stage, &partial.join("files"), &l2d.root, &staged)?;
    let stem = l2d
        .model_file
        .rsplit('/')
        .next()
        .unwrap_or("model")
        .trim_end_matches(".model3.json")
        .to_string();
    Ok(Avatar {
        id: String::new(),
        name: stem,
        kind: AvatarKind::Live2d,
        model_file: l2d.model_file,
        motions: l2d.motions,
        expressions: l2d.expressions,
        hit_areas: l2d.hit_areas,
        notes: BTreeMap::new(),
        idle: l2d.idle,
        size: files.1,
        files: files.0,
        skipped,
        created_at: now,
    })
}

/// Moves `stage/<root>` to `files` and lists what was outside it.
fn keep_root(
    stage: &Path,
    files: &Path,
    root: &str,
    staged: &archive::Staged,
) -> Result<((usize, u64), Vec<String>)> {
    let mut skipped = staged.skipped.clone();
    let mut count = 0;
    let mut size = 0;
    for p in staged.files.keys() {
        if p.starts_with(root) {
            count += 1;
            size += std::fs::metadata(stage.join(p))
                .map(|m| m.len())
                .unwrap_or(0);
        } else {
            skipped.push(p.clone());
        }
    }
    let from = if root.is_empty() {
        stage.to_path_buf()
    } else {
        stage.join(root.trim_end_matches('/'))
    };
    std::fs::rename(&from, files)?;
    let _ = std::fs::remove_dir_all(stage);
    skipped.sort();
    Ok(((count, size), skipped))
}
