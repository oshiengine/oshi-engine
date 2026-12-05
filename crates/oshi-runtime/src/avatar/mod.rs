//! Her avatar in novel mode: a Live2D model or Spine skeletons.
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
mod cubism2;
mod live2d;
pub mod runtimes;
pub mod spine;
pub mod touch;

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
    /// Spine skeletons (`.skel` or `.json`, `.atlas`, pages).
    Spine,
    /// Live2D Cubism 2 (`.model.json`, `.moc`), drawn with the legacy
    /// runtime the owner uploads.
    Cubism2,
}

impl AvatarKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AvatarKind::Live2d => "live2d",
            AvatarKind::Spine => "spine",
            AvatarKind::Cubism2 => "cubism2",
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
    /// Spine skeletons, in draw order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skeletons: Vec<spine::Skeleton>,
    /// What a motion or expression looks like, for her: keys are an
    /// expression name, a motion group or `<group>:<index>`.
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
    /// The idle motion group, when it is not `avatar.idle_motion_group`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<String>,
    /// Spine: the animation her mouth plays while she speaks; a pair
    /// (`Talk_01`) plays its `_M` half.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub talk: Option<String>,
    /// Spine: the outfit she wears unless she changed with `act`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<String>,
    /// Spine bones or IK constraints that follow the pointer; empty: by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow: Vec<String>,
    /// Spine bones or Live2D parameters that follow a drag.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drag: Vec<String>,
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

    /// Spine: the skeletons that are drawn.
    pub fn shown(&self) -> impl Iterator<Item = &spine::Skeleton> {
        self.skeletons.iter().filter(|s| !s.hidden)
    }

    /// Spine: every animation of the skeletons that are drawn, with the
    /// longest length when several have it.
    pub fn spine_animations(&self) -> Vec<spine::SpineAnimation> {
        let mut out: Vec<spine::SpineAnimation> = Vec::new();
        for a in self
            .shown()
            .filter_map(|s| s.rig.as_ref())
            .flat_map(|r| &r.animations)
        {
            match out.iter_mut().find(|x| x.name == a.name) {
                Some(x) => x.duration_ms = x.duration_ms.max(a.duration_ms),
                None => out.push(a.clone()),
            }
        }
        out
    }

    /// Spine: skins of the skeletons that are drawn.
    pub fn spine_skins(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for n in self
            .shown()
            .filter_map(|s| s.rig.as_ref())
            .flat_map(|r| &r.skins)
        {
            if !out.contains(n) {
                out.push(n.clone());
            }
        }
        out
    }

    /// Spine: the names of every skeleton are known.
    pub fn rig_read(&self) -> bool {
        self.skeletons.iter().all(|s| s.rig.is_some())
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
    /// Spine: order, offset, scale, visibility and alpha per skeleton id.
    pub skeletons: Option<BTreeMap<String, SkeletonPatch>>,
    /// Spine; empty string: none.
    pub talk: Option<String>,
    /// Spine; empty string: the default skin.
    pub skin: Option<String>,
    pub follow: Option<Vec<String>>,
    pub drag: Option<Vec<String>>,
}

/// Longest list of follow or drag names.
const MAX_FOLLOW: usize = 20;

/// The owner's choices for one skeleton in the preview.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SkeletonPatch {
    pub order: Option<u32>,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub scale: Option<f32>,
    pub hidden: Option<bool>,
    /// Premultiplied alpha, for 3.x atlases that do not say.
    pub pma: Option<bool>,
}

/// Copies a directory tree into a fresh `to` through a hidden temporary
/// folder, so a copy cut short is never taken for a finished one. Links
/// are skipped.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            let kind = e.file_type()?;
            let dest = to.join(e.file_name());
            if kind.is_dir() {
                copy(&e.path(), &dest)?;
            } else if kind.is_file() {
                std::fs::copy(e.path(), dest)?;
            }
        }
        Ok(())
    }
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let tmp = to.with_file_name(format!(".{name}.partial"));
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp)?;
    }
    copy(from, &tmp)?;
    std::fs::rename(&tmp, to)
}

/// The start of a `-legacy` id, short enough to stay a slug.
fn legacy_base(id: &str) -> String {
    let base: String = id.chars().take(28).collect();
    base.trim_end_matches('-').to_string()
}

/// A free avatar id for an old model whose id is taken: `<id>-legacy`,
/// then `-legacy-2` and on.
fn legacy_id(avatars: &Path, id: &str) -> String {
    let base = legacy_base(id);
    (1..)
        .map(|n| match n {
            1 => format!("{base}-legacy"),
            n => format!("{base}-legacy-{n}"),
        })
        .find(|c| !avatars.join(c).exists())
        .unwrap_or_default()
}

/// Whether the old model at `old` was copied before, as `id` or one of its
/// `-legacy` ids, by a start whose record a restore took away.
fn copied_before(avatars: &Path, old: &Path, id: &str) -> bool {
    let legacy = format!("{}-legacy", legacy_base(id));
    std::fs::read_dir(avatars)
        .into_iter()
        .flatten()
        .flatten()
        .any(|a| {
            let n = a.file_name().to_string_lossy().into_owned();
            (n == id || n.starts_with(&legacy)) && same_upload(old, &a.path())
        })
}

/// Whether two model folders hold the same upload: their `info.json` has
/// the same upload time. The id may differ for a `-legacy` copy.
fn same_upload(a: &Path, b: &Path) -> bool {
    let read = |p: &Path| -> Option<serde_json::Value> {
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(p.join("info.json")).ok()?).ok()?;
        Some(v["created_at"].clone()).filter(|t| !t.is_null())
    };
    matches!((read(a), read(b)), (Some(x), Some(y)) if x == y)
}

/// Kept in `<data>/live2d/` after a copy: the model ids already copied.
const COPIED: &str = ".copied-to-avatars.json";

/// Whether `run/update.json` says a new version is still on trial. An
/// unreadable marker counts as pending, to be safe.
fn update_pending(paths: &oshi_core::paths::DataPaths) -> bool {
    match std::fs::read(paths.update_marker()) {
        Ok(raw) => serde_json::from_slice::<serde_json::Value>(&raw)
            .map(|v| v["state"] == "pending")
            .unwrap_or(true),
        Err(_) => false,
    }
}

/// What [`migrate_dirs`] did on this start.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Migrated {
    pub copied: usize,
    /// `<data>/live2d/` was removed.
    pub removed: bool,
}

/// Copies models and Cubism Core from `<data>/live2d/` (before 0.16) to
/// `avatars/` and `runtimes/`. The old folder is left alone, so a rollback
/// to 0.15 during the update's health check still finds it. An old model
/// whose id already exists at the new place is copied next to it as
/// `<id>-legacy`, never dropped. On a later start, with no update pending
/// and everything copied, the old folder is removed.
pub(crate) fn migrate_dirs(paths: &oshi_core::paths::DataPaths) -> std::io::Result<Migrated> {
    let old = paths.live2d_dir();
    let mut out = Migrated::default();
    if !old.is_dir() {
        return Ok(out);
    }
    let record = old.join(COPIED);
    // Copied on an earlier start: this is a later one.
    let earlier = record.is_file();
    let mut done: std::collections::BTreeSet<String> = std::fs::read(&record)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    let avatars = paths.avatars_dir();
    if let Ok(list) = std::fs::read_dir(old.join("models")) {
        for e in list.flatten() {
            let Some(id) = e.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !e.path().is_dir() || id.starts_with('.') || done.contains(&id) {
                continue;
            }
            std::fs::create_dir_all(&avatars)?;
            let dest = avatars.join(&id);
            if !dest.exists() {
                copy_tree(&e.path(), &dest)?;
                out.copied += 1;
            } else if !copied_before(&avatars, &e.path(), &id) {
                // A newer avatar has this id; the old model goes beside it.
                let new_id = legacy_id(&avatars, &id);
                let to = avatars.join(&new_id);
                copy_tree(&e.path(), &to)?;
                let info = to.join("info.json");
                if let Ok(raw) = std::fs::read(&info)
                    && let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(&raw)
                {
                    v["id"] = serde_json::Value::String(new_id.clone());
                    write_atomic(&info, &serde_json::to_vec_pretty(&v)?)?;
                }
                tracing::warn!(id, new_id, "an old live2d model kept under a new id");
                out.copied += 1;
            }
            done.insert(id);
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
        out.copied += 1;
    }
    write_atomic(&record, &serde_json::to_vec(&done)?)?;
    if earlier && !update_pending(paths) {
        std::fs::remove_dir_all(&old)?;
        out.removed = true;
    }
    Ok(out)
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
        // Route names under /v1/avatars/ are not ids.
        while self.avatar_dir(&id).exists()
            || ["active", "runtimes", "files"].contains(&id.as_str())
        {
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
        if avatar.kind == AvatarKind::Spine {
            self.spine_fetch_missing();
        }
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
                if !m.knows(&k) {
                    return Err(oshi_core::Error::invalid(format!(
                        "`{k}` is not a motion, animation, expression or skin of this avatar"
                    )));
                }
                clean.insert(k, truncate_chars(v, 120));
            }
            m.notes = clean;
        }
        if let Some(idle) = p.idle {
            let idle = idle.trim();
            let known = match m.kind {
                AvatarKind::Spine => m.spine_animations().iter().any(|a| a.name == idle),
                _ => m.group(idle).is_some(),
            };
            if idle.is_empty() {
                m.idle = None;
            } else if known {
                m.idle = Some(idle.to_string());
            } else {
                return Err(oshi_core::Error::invalid(format!(
                    "`{idle}` is not a motion or animation of this avatar"
                )));
            }
        }
        if let Some(talk) = p.talk {
            let talk = talk.trim();
            if talk.is_empty() {
                m.talk = None;
            } else if m.kind == AvatarKind::Spine && m.spine_acts().iter().any(|a| a.name == talk) {
                m.talk = Some(talk.to_string());
            } else {
                return Err(oshi_core::Error::invalid(format!(
                    "`{talk}` is not an animation of this avatar"
                )));
            }
        }
        if let Some(skin) = p.skin {
            let skin = skin.trim();
            if skin.is_empty() {
                m.skin = None;
            } else if m.spine_skins().iter().any(|k| k == skin) {
                m.skin = Some(skin.to_string());
            } else {
                return Err(oshi_core::Error::invalid(format!(
                    "`{skin}` is not a skin of this avatar"
                )));
            }
            // A new default replaces what she changed into.
            self.set_outfit(&m.id, None).await?;
        }
        for (list, slot, what) in [
            (p.follow, &mut m.follow, "follow"),
            (p.drag, &mut m.drag, "drag"),
        ] {
            let Some(list) = list else {
                continue;
            };
            let mut clean: Vec<String> = Vec::new();
            for n in list {
                let n = n.trim();
                if n.is_empty() || clean.iter().any(|x| x == n) {
                    continue;
                }
                if n.chars().count() > 100 || clean.len() >= MAX_FOLLOW {
                    return Err(oshi_core::Error::invalid(format!(
                        "{what}: at most {MAX_FOLLOW} names of up to 100 characters"
                    )));
                }
                clean.push(n.to_string());
            }
            *slot = clean;
        }
        if let Some(list) = p.skeletons {
            let mut moved = std::collections::BTreeSet::new();
            for (sid, sp) in list {
                let sk = m
                    .skeletons
                    .iter_mut()
                    .find(|s| s.id == sid)
                    .ok_or_else(|| {
                        oshi_core::Error::invalid(format!(
                            "`{sid}` is not a skeleton of this avatar"
                        ))
                    })?;
                let finite = |v: f32, lo: f32, hi: f32, what: &str| {
                    if v.is_finite() && (lo..=hi).contains(&v) {
                        Ok(v)
                    } else {
                        Err(oshi_core::Error::invalid(format!(
                            "{what} must be between {lo} and {hi}"
                        )))
                    }
                };
                if let Some(v) = sp.x {
                    sk.x = finite(v, -2.0, 2.0, "x")?;
                }
                if let Some(v) = sp.y {
                    sk.y = finite(v, -2.0, 2.0, "y")?;
                }
                if let Some(v) = sp.scale {
                    sk.scale = finite(v, 0.05, 10.0, "scale")?;
                }
                if let Some(v) = sp.hidden {
                    sk.hidden = v;
                }
                if let Some(v) = sp.pma {
                    sk.pma = v;
                    sk.pma_from = spine::PmaFrom::Owner;
                }
                if let Some(o) = sp.order {
                    sk.order = o;
                    moved.insert(sid.clone());
                }
            }
            // Orders stay 0..n; a moved skeleton goes before the one it took the place of.
            let before: Vec<String> = m.skeletons.iter().map(|s| s.id.clone()).collect();
            m.skeletons.sort_by_key(|s| {
                (
                    s.order,
                    !moved.contains(&s.id),
                    before.iter().position(|x| *x == s.id),
                )
            });
            for (i, s) in m.skeletons.iter_mut().enumerate() {
                s.order = i as u32;
            }
        }
        self.write_avatar(&m)?;
        if self.config().avatar.active_model() == Some(id) {
            self.avatar_changed();
        }
        Ok(m)
    }

    /// Names a browser runtime read from the skeletons (binary ones cannot
    /// be read here). Replaces what was known for those skeletons.
    pub async fn avatar_set_rig(
        &self,
        id: &str,
        rigs: BTreeMap<String, spine::Rig>,
    ) -> Result<Avatar> {
        let mut m = self
            .read_avatar(id)
            .ok_or_else(|| oshi_core::Error::not_found(format!("avatar {id}")))?;
        for (sid, rig) in rigs {
            let sk = m
                .skeletons
                .iter_mut()
                .find(|s| s.id == sid)
                .ok_or_else(|| {
                    oshi_core::Error::invalid(format!("`{sid}` is not a skeleton of this avatar"))
                })?;
            sk.rig = Some(rig.cleaned());
        }
        if m.idle.is_none() && m.kind == AvatarKind::Spine {
            m.idle = spine_idle(&m.spine_animations());
        }
        if m.talk.is_none() && m.kind == AvatarKind::Spine {
            m.talk = spine_talk(&m);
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
        self.set_outfit(id, None).await?;
        let mut cfg = self.config();
        if cfg.avatar.active_model() == Some(id) {
            cfg.avatar.model = None;
            if let Err(e) = self.apply_config(cfg).await {
                tracing::warn!(error = %e, "could not clear avatar.model");
            }
        }
        Ok(true)
    }

    /// What she changed into with `act`, kept until the owner picks another
    /// default skin or she changes again.
    pub(crate) async fn outfit(&self, id: &str) -> Option<String> {
        let key = format!("avatars.outfit.{id}");
        self.inner
            .db
            .call(move |c| oshi_store::settings::get(c, &key))
            .await
            .ok()
            .flatten()
    }

    pub(crate) async fn set_outfit(&self, id: &str, skin: Option<&str>) -> Result<()> {
        let key = format!("avatars.outfit.{id}");
        let now = self.now();
        let skin = skin.map(str::to_string);
        self.inner
            .db
            .call(move |c| match skin {
                Some(s) => oshi_store::settings::set(c, &key, &s, now),
                None => oshi_store::settings::delete(c, &key),
            })
            .await
    }

    /// The active avatar with a signed URL for its files, under `prefix`
    /// (`/v1/avatars/files/` or the old `/v1/live2d/files/`).
    pub async fn avatar_active_view(&self, prefix: &str) -> Result<Option<ActiveAvatar>> {
        let Some(model) = self.avatar_active() else {
            return Ok(None);
        };
        self.avatar_view_of(model, prefix).await.map(Some)
    }

    /// Any avatar with signed URLs, for the preview.
    pub async fn avatar_view(&self, id: &str) -> Result<ActiveAvatar> {
        let model = self
            .read_avatar(id)
            .ok_or_else(|| oshi_core::Error::not_found(format!("avatar {id}")))?;
        self.avatar_view_of(model, "/v1/avatars/files/").await
    }

    async fn avatar_view_of(&self, mut model: Avatar, prefix: &str) -> Result<ActiveAvatar> {
        if let Some(o) = self.outfit(&model.id).await
            && model.spine_skins().contains(&o)
        {
            model.skin = Some(o);
        }
        let (token, expires_at) = self
            .sign_file(crate::signing::FileKind::Avatar, &model.id)
            .await?;
        let base_url = format!("{prefix}{token}/");
        let cfg = self.config().avatar;
        Ok(ActiveAvatar {
            url: match model.kind {
                AvatarKind::Spine => base_url.clone(),
                _ => format!("{base_url}{}", model.model_file),
            },
            base_url,
            expires_at,
            idle_motion_group: self.avatar_idle(&model),
            model,
            scale: cfg.scale,
            emotion_expressions: cfg.emotion_expressions,
        })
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

/// What the importer takes a file for, in a word: `image`, `atlas`,
/// `spine_binary 4.2.43`, `none` and so on. For tests and tools.
pub fn archive_sniff(name: &str, bytes: &[u8]) -> String {
    use archive::Sniffed as S;
    match archive::sniff(&archive::strip_unity(name), bytes) {
        None => "none".into(),
        Some(S::Image) => "image".into(),
        Some(S::Audio) => "audio".into(),
        Some(S::Model3) => "model3".into(),
        Some(S::Motion3) => "motion3".into(),
        Some(S::Expression3) => "expression3".into(),
        Some(S::Model2) => "model2".into(),
        Some(S::Moc3) => "moc3".into(),
        Some(S::Moc2) => "moc2".into(),
        Some(S::Mtn) => "mtn".into(),
        Some(S::SpineJson(v)) => format!("spine_json {v}"),
        Some(S::SpineBinary(v)) => format!("spine_binary {v}"),
        Some(S::Atlas) => "atlas".into(),
        Some(S::Json) => "json".into(),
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
    let mut skeletons = spine::find(&staged, &stage)?;
    let has_live2d = staged
        .files
        .values()
        .any(|k| matches!(k, archive::Sniffed::Model3 | archive::Sniffed::Moc3));
    if has_live2d && !skeletons.is_empty() {
        return Err(oshi_core::Error::invalid(
            "the archive holds both a Live2D model and Spine skeletons; upload one avatar per zip",
        ));
    }
    let l2d = live2d::find(&mut staged, &stage)?;
    let mut avatar = Avatar {
        id: String::new(),
        name: String::new(),
        kind: AvatarKind::Live2d,
        model_file: String::new(),
        motions: Vec::new(),
        expressions: Vec::new(),
        hit_areas: Vec::new(),
        skeletons: Vec::new(),
        notes: BTreeMap::new(),
        idle: None,
        talk: None,
        skin: None,
        follow: Vec::new(),
        drag: Vec::new(),
        size: 0,
        files: 0,
        skipped: Vec::new(),
        created_at: now,
    };
    match (l2d, skeletons.is_empty()) {
        (Some(l2d), _) => {
            let ((files, size), skipped) =
                keep_root(&stage, &partial.join("files"), &l2d.root, &staged)?;
            avatar.name = l2d
                .model_file
                .rsplit('/')
                .next()
                .unwrap_or("model")
                .trim_end_matches(".model3.json")
                .to_string();
            avatar.model_file = l2d.model_file;
            avatar.motions = l2d.motions;
            avatar.expressions = l2d.expressions;
            avatar.hit_areas = l2d.hit_areas;
            avatar.idle = l2d.idle;
            (avatar.files, avatar.size, avatar.skipped) = (files, size, skipped);
        }
        (None, false) => {
            for s in &skeletons {
                let build = runtimes::spine_runtime(&s.runtime);
                if s.binary && build.is_some_and(|b| !b.binary) {
                    return Err(oshi_core::Error::invalid(format!(
                        "{} is a binary Spine {} skeleton; the official Spine {} runtime for the web reads JSON skeletons only",
                        s.file, s.version, s.runtime
                    )));
                }
            }
            let root = spine::common_root(&skeletons);
            spine::strip_root(&mut skeletons, &root);
            let ((files, size), skipped) =
                keep_root(&stage, &partial.join("files"), &root, &staged)?;
            avatar.kind = AvatarKind::Spine;
            avatar.name = skeletons
                .iter()
                .find(|s| s.order as usize == skeletons.len() / 2)
                .or(skeletons.first())
                .map(|s| s.id.clone())
                .unwrap_or_default();
            avatar.skeletons = skeletons;
            avatar.idle = spine_idle(&avatar.spine_animations());
            avatar.talk = spine_talk(&avatar);
            (avatar.files, avatar.size, avatar.skipped) = (files, size, skipped);
        }
        (None, true) => {
            let Some(c2) = cubism2::find(&staged, &stage)? else {
                return Err(oshi_core::Error::invalid(
                    "no avatar in the archive: a Live2D model needs a .model3.json, .moc3 or .model.json, Spine a .skel or .json skeleton with its .atlas",
                ));
            };
            let ((files, size), skipped) =
                keep_root(&stage, &partial.join("files"), &c2.root, &staged)?;
            avatar.kind = AvatarKind::Cubism2;
            avatar.name = c2
                .model_file
                .rsplit('/')
                .next()
                .unwrap_or("model")
                .trim_end_matches(".model.json")
                .trim_end_matches(".json")
                .to_string();
            avatar.model_file = c2.model_file;
            avatar.motions = c2.motions;
            avatar.expressions = c2.expressions;
            avatar.hit_areas = c2.hit_areas;
            avatar.idle = c2.idle;
            (avatar.files, avatar.size, avatar.skipped) = (files, size, skipped);
        }
    }
    Ok(avatar)
}

/// The talk animation of a Spine rig, found by name: `talk`, a
/// `Talk_01` pair, or one with talk in its name.
fn spine_talk(a: &Avatar) -> Option<String> {
    let acts = a.spine_acts();
    let lower = |n: &str| n.to_ascii_lowercase();
    acts.iter()
        .find(|x| lower(&x.name) == "talk")
        .or_else(|| {
            acts.iter()
                .find(|x| lower(&x.name).starts_with("talk") && x.parts.len() == 2)
        })
        .or_else(|| acts.iter().find(|x| lower(&x.name).starts_with("talk")))
        .or_else(|| acts.iter().find(|x| lower(&x.name).contains("talk")))
        .map(|x| x.name.clone())
}

/// The idle animation of a Spine rig, found by name.
fn spine_idle(anims: &[spine::SpineAnimation]) -> Option<String> {
    let lower = |a: &spine::SpineAnimation| a.name.to_ascii_lowercase();
    anims
        .iter()
        .find(|a| lower(a) == "idle")
        .or_else(|| anims.iter().find(|a| lower(a).starts_with("idle")))
        .or_else(|| {
            anims
                .iter()
                .find(|a| lower(a) == "normal" || lower(a) == "stand")
        })
        .or_else(|| anims.iter().find(|a| lower(a).contains("idle")))
        .map(|a| a.name.clone())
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
