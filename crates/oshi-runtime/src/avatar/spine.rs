//! Spine skeletons: version, atlas pages, premultiplied alpha, and the
//! names `act` needs.
//!
//! An upload may hold several skeletons (a Blue Archive lobby and its
//! background, Azur Lane's `_T`, `_B` and `_M` parts). Each one is paired
//! with its atlas and drawn in an order guessed from its name.
//!
//! JSON skeletons are read here for their animations, skins, slots, bones
//! and bounding boxes. Binary ones are only read for their version: the
//! browser runtime reads the rest in the preview and posts it back
//! (`PUT /v1/avatars/{id}/rig`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use oshi_core::text::truncate_chars;
use oshi_core::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::archive::{Sniffed, Staged};
use super::runtimes;

/// Names kept per skeleton at most, so a broken rig cannot grow info.json.
const MAX_NAMES: usize = 1000;
const MAX_NAME_CHARS: usize = 100;

/// Where the premultiplied alpha flag came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PmaFrom {
    /// The atlas says so (`pma:` in 4.x atlases).
    #[default]
    Atlas,
    /// A guess from the texture pixels (3.x atlases have no flag).
    Guess,
    /// The owner set it in the preview.
    Owner,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SpineAnimation {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// What a skeleton holds, by name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rig {
    #[serde(default)]
    pub animations: Vec<SpineAnimation>,
    #[serde(default)]
    pub skins: Vec<String>,
    #[serde(default)]
    pub slots: Vec<String>,
    #[serde(default)]
    pub bones: Vec<String>,
    /// Names of bounding box attachments.
    #[serde(default)]
    pub bounding_boxes: Vec<String>,
    /// IK constraints.
    #[serde(default)]
    pub ik: Vec<String>,
}

impl Rig {
    /// Cuts names to size and drops duplicates and empty ones.
    pub fn cleaned(mut self) -> Self {
        let clean = |v: &mut Vec<String>| {
            let mut seen = BTreeSet::new();
            v.retain_mut(|n| {
                *n = truncate_chars(n.trim(), MAX_NAME_CHARS);
                !n.is_empty() && seen.insert(n.clone())
            });
            v.truncate(MAX_NAMES);
        };
        clean(&mut self.skins);
        clean(&mut self.slots);
        clean(&mut self.bones);
        clean(&mut self.bounding_boxes);
        clean(&mut self.ik);
        let mut seen = BTreeSet::new();
        self.animations.retain_mut(|a| {
            a.name = truncate_chars(a.name.trim(), MAX_NAME_CHARS);
            !a.name.is_empty() && seen.insert(a.name.clone())
        });
        self.animations.truncate(MAX_NAMES);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skeleton {
    /// Unique within the avatar: the file name without its extension.
    pub id: String,
    /// The `.skel` or `.json` inside the avatar files.
    pub file: String,
    pub atlas: String,
    /// Texture pages the atlas names, inside the avatar files.
    #[serde(default)]
    pub pages: Vec<String>,
    /// As written in the skeleton, e.g. `3.8.99`.
    pub version: String,
    /// The runtime that plays it, `major.minor`.
    pub runtime: String,
    pub binary: bool,
    pub pma: bool,
    #[serde(default)]
    pub pma_from: PmaFrom,
    /// Draw order, lower first (behind).
    pub order: u32,
    /// Offset in stage heights and size relative to the avatar.
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default = "one")]
    pub scale: f32,
    #[serde(default)]
    pub hidden: bool,
    /// Names in the skeleton; `None` until read (binary skeletons are
    /// read by the browser runtime).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<Rig>,
}

fn one() -> f32 {
    1.0
}

/// The version in a binary skeleton header, when it is one.
pub fn binary_version(b: &[u8]) -> Option<String> {
    super::archive::spine_binary_version(b)
}

/// `3.8.99` -> `3.8`.
pub fn major_minor(v: &str) -> String {
    v.split('.').take(2).collect::<Vec<_>>().join(".")
}

/// Page names of an atlas: the first line of each block of lines, and
/// whether each says `pma: true`.
pub fn atlas_pages(text: &str) -> Vec<(String, Option<bool>)> {
    let mut out: Vec<(String, Option<bool>)> = Vec::new();
    let mut new_block = true;
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() {
            new_block = true;
            continue;
        }
        if new_block {
            new_block = false;
            out.push((l.to_string(), None));
            continue;
        }
        if let Some((k, v)) = l.split_once(':')
            && k.trim() == "pma"
            && let Some(last) = out.last_mut()
        {
            last.1 = Some(v.trim().eq_ignore_ascii_case("true"));
        }
    }
    out
}

/// The longest `"time"` in an animation, in milliseconds.
fn max_time(v: &Value, best: &mut f64) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if k == "time"
                    && let Some(t) = x.as_f64()
                    && t.is_finite()
                    && t > *best
                {
                    *best = t;
                }
                max_time(x, best);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| max_time(x, best)),
        _ => {}
    }
}

fn names(v: &Value, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x["name"].as_str().map(str::to_string))
        .collect()
}

/// Names in a JSON skeleton. Skins are an object before 3.8 and a list since.
pub fn json_rig(v: &Value) -> Rig {
    let mut rig = Rig {
        bones: names(v, "bones"),
        slots: names(v, "slots"),
        ik: names(v, "ik"),
        ..Default::default()
    };
    if let Some(anims) = v["animations"].as_object() {
        for (name, a) in anims {
            let mut t = 0.0;
            max_time(a, &mut t);
            rig.animations.push(SpineAnimation {
                name: name.clone(),
                duration_ms: Some((t * 1000.0).round() as u64),
            });
        }
    }
    let mut skins: Vec<(String, &Value)> = Vec::new();
    match &v["skins"] {
        Value::Object(m) => skins.extend(m.iter().map(|(k, x)| (k.clone(), x))),
        Value::Array(a) => skins.extend(
            a.iter()
                .filter_map(|s| Some((s["name"].as_str()?.to_string(), &s["attachments"]))),
        ),
        _ => {}
    }
    for (name, attachments) in skins {
        rig.skins.push(name);
        for slot in attachments.as_object().into_iter().flat_map(|m| m.values()) {
            for (key, att) in slot.as_object().into_iter().flatten() {
                if att["type"].as_str() == Some("boundingbox") {
                    let n = att["name"].as_str().unwrap_or(key);
                    rig.bounding_boxes.push(n.to_string());
                }
            }
        }
    }
    rig.cleaned()
}

/// Draw order from a part name: backgrounds first, then Azur Lane's
/// `_M` parts, plain skeletons, `_T` parts and foregrounds.
fn order_rank(id: &str) -> u32 {
    let l = id.to_ascii_lowercase();
    let ends = |s: &[&str]| s.iter().any(|x| l.ends_with(x));
    if ends(&["_bg", "_back", "_background", "_b", "-bg"]) {
        0
    } else if ends(&["_m", "_mid"]) {
        1
    } else if ends(&["_t", "_top"]) {
        3
    } else if ends(&["_fg", "_front", "_f"]) {
        4
    } else {
        2
    }
}

/// Whether a straight-alpha texture is likely: many half transparent
/// pixels brighter than their alpha. `None` when it cannot tell.
pub fn guess_pma(png: &Path) -> Option<bool> {
    let file = std::fs::File::open(png).ok()?;
    let mut dec = png::Decoder::new(std::io::BufReader::new(file));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().ok()?;
    let (color, _) = reader.output_color_type();
    let channels = match color {
        png::ColorType::Rgba => 4,
        png::ColorType::GrayscaleAlpha => 2,
        _ => return None,
    };
    let height = reader.info().height.max(1);
    let step = (height / 256).max(1);
    let (mut translucent, mut brighter) = (0u64, 0u64);
    let mut y = 0;
    while let Ok(Some(row)) = reader.next_row() {
        if y % step == 0 {
            for px in row.data().chunks_exact(channels) {
                let a = px[channels - 1];
                if a == 0 || a == 255 {
                    continue;
                }
                translucent += 1;
                let max = px[..channels - 1].iter().copied().max().unwrap_or(0);
                if max > a.saturating_add(2) {
                    brighter += 1;
                }
            }
        }
        y += 1;
    }
    if translucent < 50 {
        return None;
    }
    Some(brighter * 100 < translucent * 2)
}

/// Finds Spine skeletons among the staged files and pairs each with its
/// atlas. An empty list when there are none.
pub(super) fn find(staged: &Staged, dir: &Path) -> Result<Vec<Skeleton>> {
    let skels: Vec<(&String, &Sniffed)> = staged
        .files
        .iter()
        .filter(|(_, k)| matches!(k, Sniffed::SpineBinary(_) | Sniffed::SpineJson(_)))
        .collect();
    if skels.is_empty() {
        return Ok(Vec::new());
    }
    let atlases: Vec<&String> = staged
        .files
        .iter()
        .filter(|(_, k)| **k == Sniffed::Atlas)
        .map(|(p, _)| p)
        .collect();
    let stem = |p: &str| {
        let f = p.rsplit('/').next().unwrap_or(p);
        f.split('.').next().unwrap_or(f).to_string()
    };
    let lower: BTreeMap<String, &String> = staged
        .files
        .keys()
        .map(|p| (p.to_ascii_lowercase(), p))
        .collect();
    let mut out = Vec::new();
    let mut ids: BTreeSet<String> = BTreeSet::new();
    for (path, kind) in skels {
        let (version, binary) = match kind {
            Sniffed::SpineBinary(v) => (v.clone(), true),
            Sniffed::SpineJson(v) => (v.clone(), false),
            _ => continue,
        };
        let runtime = major_minor(&version);
        if runtimes::spine_runtime(&runtime).is_none() {
            return Err(Error::invalid(format!(
                "{path} is Spine {version}; supported are Spine {}",
                runtimes::spine_versions().join(", ")
            )));
        }
        let s = stem(path);
        // Its atlas: the same name, else the longest name it starts with,
        // else the only one.
        let atlas = atlases
            .iter()
            .find(|a| stem(a) == s)
            .or_else(|| {
                atlases
                    .iter()
                    .filter(|a| s.starts_with(&stem(a)))
                    .max_by_key(|a| stem(a).len())
            })
            .or(if atlases.len() == 1 {
                atlases.first()
            } else {
                None
            })
            .ok_or_else(|| Error::invalid(format!("{path} has no .atlas next to it")))?;
        let text = std::fs::read_to_string(dir.join(atlas))
            .map_err(|e| Error::invalid(format!("{atlas}: {e}")))?;
        let base = match atlas.rfind('/') {
            Some(i) => &atlas[..=i],
            None => "",
        };
        let mut pages = Vec::new();
        let mut pma_flags = Vec::new();
        for (page, pma) in atlas_pages(&text) {
            let want = format!("{base}{page}");
            let found = staged
                .files
                .get_key_value(&want)
                .map(|(k, _)| k)
                .or_else(|| lower.get(&want.to_ascii_lowercase()).copied())
                .ok_or_else(|| {
                    Error::invalid(format!("{atlas} names {page}, which is not in the archive"))
                })?;
            pages.push(found.clone());
            pma_flags.push(pma);
        }
        if pages.is_empty() {
            return Err(Error::invalid(format!("{atlas} names no texture pages")));
        }
        let (pma, pma_from) = if runtime.starts_with('4') {
            (pma_flags.contains(&Some(true)), PmaFrom::Atlas)
        } else {
            let guess = pages
                .iter()
                .filter(|p| p.to_ascii_lowercase().ends_with(".png"))
                .find_map(|p| guess_pma(&dir.join(p)));
            (guess.unwrap_or(false), PmaFrom::Guess)
        };
        let rig = if binary {
            None
        } else {
            let raw = std::fs::read(dir.join(path))?;
            let v: Value =
                serde_json::from_slice(&raw).map_err(|e| Error::invalid(format!("{path}: {e}")))?;
            Some(json_rig(&v))
        };
        let mut id = s.clone();
        let mut n = 2;
        while !ids.insert(id.clone()) {
            id = format!("{s}-{n}");
            n += 1;
        }
        out.push(Skeleton {
            id,
            file: path.clone(),
            atlas: (*atlas).clone(),
            pages,
            version,
            runtime,
            binary,
            pma,
            pma_from,
            order: 0,
            x: 0.0,
            y: 0.0,
            scale: 1.0,
            hidden: false,
            rig,
        });
    }
    out.sort_by(|a, b| {
        order_rank(&a.id)
            .cmp(&order_rank(&b.id))
            .then(a.id.cmp(&b.id))
    });
    for (i, s) in out.iter_mut().enumerate() {
        s.order = i as u32;
    }
    Ok(out)
}

/// The folder every skeleton, atlas and page sits in, with a trailing `/`.
pub(super) fn common_root(skels: &[Skeleton]) -> String {
    let mut paths = skels
        .iter()
        .flat_map(|s| [&s.file, &s.atlas].into_iter().chain(s.pages.iter()));
    let Some(first) = paths.next() else {
        return String::new();
    };
    let mut root: Vec<&str> = first.split('/').collect();
    root.pop();
    for p in paths {
        let parts: Vec<&str> = p.split('/').collect();
        let dirs = &parts[..parts.len() - 1];
        let same = root.iter().zip(dirs).take_while(|(a, b)| a == b).count();
        root.truncate(same);
    }
    if root.is_empty() {
        String::new()
    } else {
        format!("{}/", root.join("/"))
    }
}

/// Paths of every skeleton made relative to `root`.
pub(super) fn strip_root(skels: &mut [Skeleton], root: &str) {
    let cut = |p: &mut String| {
        if let Some(r) = p.strip_prefix(root) {
            *p = r.to_string();
        }
    };
    for s in skels {
        cut(&mut s.file);
        cut(&mut s.atlas);
        s.pages.iter_mut().for_each(cut);
    }
}
