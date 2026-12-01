//! Novel mode locations. One TOML file per scene in
//! `<data>/character/scenes/<id>.toml`; the id is the file name.
//!
//! `activities` says where she is on her own: a block of her day plan
//! puts her in the first scene (by `order`) with a matching entry. An
//! entry is an activity name (`social`) or an activity with words from the
//! block label (`social:coffee` matches "meeting friends for coffee").
//! Entries with words win over plain ones, so `meal:dinner` at home and
//! `meal` at the office can live side by side.

use std::path::{Path, PathBuf};

use oshi_core::ids::MediaId;
use oshi_core::paths::{DataPaths, write_atomic};
use oshi_core::text::is_slug;
use oshi_core::{Error, Result};
use oshi_life::{Activity, Block};
use serde::{Deserialize, Serialize};

/// Written when the default scenes were put in place, so deleting all of
/// them does not bring them back.
const SEEDED_MARKER: &str = ".seeded";

const DEFAULTS: &[(&str, &str)] = &[
    (
        "her-room",
        include_str!("../../../assets/scenes/her-room.toml"),
    ),
    ("cafe", include_str!("../../../assets/scenes/cafe.toml")),
    ("park", include_str!("../../../assets/scenes/park.toml")),
];

const MAX_NAME: usize = 80;
const MAX_DESCRIPTION: usize = 2000;
const MAX_ACTIVITIES: usize = 40;
const MAX_LABEL: usize = 60;

/// What kind of place a scene is. UIs pick an icon or a fallback look by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneKind {
    /// The user's home.
    Home,
    /// Her home.
    HerHome,
    Cafe,
    Park,
    Street,
    Work,
    School,
    Shop,
    #[default]
    Other,
}

/// One location. The file holds everything but `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub id: String,
    pub name: String,
    /// Prompt text about the place, shown to her while she is there.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub kind: SceneKind,
    /// Media id of the background image (pinned).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<MediaId>,
    /// Background used at night, when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_night: Option<MediaId>,
    /// Blocks of her day she spends here on her own.
    #[serde(default)]
    pub activities: Vec<String>,
    /// The user can go here by themselves.
    #[serde(default)]
    pub public: bool,
    /// Lower first, in pickers and when two scenes match a block.
    #[serde(default)]
    pub order: i64,
    /// Id of the place this scene is at, for travel times between scenes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
}

/// A scene without its id, as written to disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SceneFile {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    kind: SceneKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    background: Option<MediaId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    background_night: Option<MediaId>,
    #[serde(default)]
    activities: Vec<String>,
    #[serde(default)]
    public: bool,
    #[serde(default)]
    order: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    place: Option<String>,
}

impl SceneFile {
    fn into_scene(self, id: &str) -> Scene {
        Scene {
            id: id.to_string(),
            name: self.name,
            description: self.description,
            kind: self.kind,
            background: self.background,
            background_night: self.background_night,
            activities: self.activities,
            public: self.public,
            order: self.order,
            place: self.place,
        }
    }

    fn from_scene(s: &Scene) -> Self {
        Self {
            name: s.name.clone(),
            description: s.description.clone(),
            kind: s.kind,
            background: s.background,
            background_night: s.background_night,
            activities: s.activities.clone(),
            public: s.public,
            order: s.order,
            place: s.place.clone(),
        }
    }
}

/// An `activities` entry: an activity and optional words from the label.
fn parse_entry(entry: &str) -> Option<(Activity, Option<String>)> {
    let (act, words) = match entry.split_once(':') {
        Some((a, w)) => (a, Some(w.trim().to_lowercase())),
        None => (entry, None),
    };
    let act = Activity::parse(act)?;
    match words {
        Some(w) if w.is_empty() || w.chars().count() > MAX_LABEL => None,
        w => Some((act, w)),
    }
}

impl Scene {
    pub fn validate(&self) -> Result<()> {
        if !is_slug(&self.id) {
            return Err(Error::invalid(format!(
                "scene id `{}` must be lowercase letters, digits and -, at most 40",
                self.id
            )));
        }
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return Err(Error::invalid(format!(
                "scene name must have 1 to {MAX_NAME} characters"
            )));
        }
        if self.description.chars().count() > MAX_DESCRIPTION {
            return Err(Error::invalid(format!(
                "scene description is longer than {MAX_DESCRIPTION} characters"
            )));
        }
        if self.activities.len() > MAX_ACTIVITIES {
            return Err(Error::invalid(format!(
                "a scene has at most {MAX_ACTIVITIES} activities"
            )));
        }
        for a in &self.activities {
            if parse_entry(a).is_none() {
                let names: Vec<&str> = Activity::ALL.iter().map(|a| a.as_str()).collect();
                return Err(Error::invalid(format!(
                    "activity `{a}` is not one of {} (optionally followed by `:words of the label`)",
                    names.join(", ")
                )));
            }
        }
        if !(-1_000_000..=1_000_000).contains(&self.order) {
            return Err(Error::invalid("scene order is out of range"));
        }
        if let Some(p) = &self.place
            && !is_slug(p)
        {
            return Err(Error::invalid(format!("`{p}` is not a place id")));
        }
        Ok(())
    }

    /// How well a block of her day matches: 2 with label words, 1 plain, 0 not.
    pub fn matches(&self, block: &Block) -> u8 {
        let label = block.label.to_lowercase();
        let mut best = 0;
        for e in &self.activities {
            match parse_entry(e) {
                Some((a, Some(words))) if a == block.activity && label.contains(&words) => {
                    return 2;
                }
                Some((a, None)) if a == block.activity => best = 1,
                _ => {}
            }
        }
        best
    }

    /// The background for the time of day: the night one when it is
    /// night and there is one.
    pub fn background_for(&self, night: bool) -> Option<MediaId> {
        if night {
            self.background_night.or(self.background)
        } else {
            self.background
        }
    }

    /// Media ids this scene uses.
    pub fn media(&self) -> Vec<MediaId> {
        self.background
            .into_iter()
            .chain(self.background_night)
            .collect()
    }
}

/// The scene a block of her day puts her in, if any. An activity that
/// names a scene puts her there; one somewhere else, or on the way, keeps
/// her away. A block of her week that names a scene puts her there
/// instead of the scene matched by activity.
pub fn place_for<'a>(scenes: &'a [Scene], block: &Block) -> Option<&'a Scene> {
    if let Some(s) = block
        .fixed
        .as_ref()
        .filter(|f| !f.travel && block.planned.is_none())
        .and_then(|f| f.scene.as_deref())
        .and_then(|id| scenes.iter().find(|s| s.id == id))
    {
        return Some(s);
    }
    if let Some(p) = &block.planned {
        if let Some(s) = p
            .scene
            .as_deref()
            .and_then(|id| scenes.iter().find(|s| s.id == id))
        {
            return Some(s);
        }
        if p.away {
            return None;
        }
    }
    let best = scenes.iter().map(|s| s.matches(block)).max()?;
    if best == 0 {
        return None;
    }
    // `scenes` is sorted by order, so the first hit wins.
    scenes.iter().find(|s| s.matches(block) == best)
}

fn file(paths: &DataPaths, id: &str) -> PathBuf {
    paths.scenes_dir().join(format!("{id}.toml"))
}

fn read_one(path: &Path) -> Result<Scene> {
    let id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let raw = std::fs::read_to_string(path).map_err(|e| Error::from(e).context(path.display()))?;
    let f: SceneFile =
        toml::from_str(&raw).map_err(|e| Error::invalid(format!("{}: {e}", path.display())))?;
    let s = f.into_scene(&id);
    s.validate().map_err(|e| e.context(path.display()))?;
    Ok(s)
}

/// Every valid scene, by `order` then id. Broken files are skipped.
pub fn list(paths: &DataPaths) -> Vec<Scene> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(paths.scenes_dir()) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("toml") {
            continue;
        }
        match read_one(&p) {
            Ok(s) => out.push(s),
            Err(err) => tracing::warn!(error = %err, "scene skipped"),
        }
    }
    out.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
    out
}

pub fn get(paths: &DataPaths, id: &str) -> Option<Scene> {
    if !is_slug(id) {
        return None;
    }
    let p = file(paths, id);
    p.is_file().then(|| read_one(&p).ok()).flatten()
}

pub fn exists(paths: &DataPaths, id: &str) -> bool {
    is_slug(id) && file(paths, id).is_file()
}

pub fn save(paths: &DataPaths, s: &Scene) -> Result<()> {
    s.validate()?;
    let text = toml::to_string_pretty(&SceneFile::from_scene(s))?;
    write_atomic(&file(paths, &s.id), text.as_bytes())?;
    Ok(())
}

pub fn delete(paths: &DataPaths, id: &str) -> Result<bool> {
    if !is_slug(id) {
        return Ok(false);
    }
    match std::fs::remove_file(file(paths, id)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Puts the default scenes (her room, a café, a park) in place when the
/// scenes directory has never had any. Returns how many were written.
pub fn seed_defaults(paths: &DataPaths) -> Result<usize> {
    let dir = paths.scenes_dir();
    std::fs::create_dir_all(&dir)?;
    let marker = dir.join(SEEDED_MARKER);
    if marker.exists() {
        return Ok(0);
    }
    let has_any = std::fs::read_dir(&dir)?
        .flatten()
        .any(|e| e.path().extension().and_then(|x| x.to_str()) == Some("toml"));
    let mut n = 0;
    if !has_any {
        for (id, text) in DEFAULTS {
            write_atomic(&file(paths, id), text.as_bytes())?;
            n += 1;
        }
    }
    write_atomic(&marker, b"")?;
    Ok(n)
}
