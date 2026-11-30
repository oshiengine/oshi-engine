//! `oshi-module.toml`, the file every module ships at its root.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use oshi_core::scope::{AccessLevel, Scope};
use oshi_core::{Error, Result};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// File name of the manifest inside a module directory.
pub const MANIFEST_FILE: &str = "oshi-module.toml";

/// `^[a-z0-9][a-z0-9-]{0,39}$`
pub fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= 40
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Errors unless `id` is a valid module id.
pub fn check_id(id: &str) -> Result<()> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "`{id}` is not a module id (lowercase letters, digits and `-`, at most 40)"
        )))
    }
}

/// True when `engine` satisfies `req`. A prerelease engine is also matched
/// by its release version, so `>=0.1.0` accepts `0.2.0-beta.1`.
pub fn engine_matches(req: &VersionReq, engine: &Version) -> bool {
    req.matches(engine)
        || (!engine.pre.is_empty()
            && req.matches(&Version::new(engine.major, engine.minor, engine.patch)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleKind {
    /// Delivers messages for a chat platform.
    Platform,
    /// Gives the character tools.
    Tool,
    /// A user interface.
    Ui,
    /// Novel mode front end.
    Novel,
    #[default]
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub module: ModuleMeta,
    /// The process to run. UI-only modules have none.
    #[serde(default)]
    pub entry: Option<Entry>,
    /// A web UI part the engine serves.
    #[serde(default)]
    pub ui: Option<UiSpec>,
    /// Adds themes, stickers or attachments to another module's UI part.
    #[serde(default)]
    pub extension: Option<ExtensionSpec>,
    #[serde(default)]
    pub settings: BTreeMap<String, SettingSpec>,
}

/// `[extension]`: a sub-module of a UI part, such as the web chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionSpec {
    /// Id of the UI module it extends, e.g. `webchat`.
    pub extends: String,
    /// Directory with the files clients may load, e.g. `assets`. Themes
    /// and stickers must be inside it.
    #[serde(default)]
    pub files: Option<String>,
    #[serde(default)]
    pub themes: Vec<ThemeSpec>,
    #[serde(default)]
    pub stickers: Vec<StickerSpec>,
    /// What people can send from the part: `image`, `audio`. `image` also
    /// lets her send photos from her album there.
    #[serde(default)]
    pub attachments: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeSpec {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// CSS file setting the part's theme tokens under `[data-theme="<id>"]`.
    pub css: String,
    /// `dark` or `light`, so the part can pick matching icons.
    #[serde(default = "dark")]
    pub scheme: String,
}

fn dark() -> String {
    "dark".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerSpec {
    /// The emoji she picks it by.
    pub emoji: String,
    /// Image file (svg, png, webp or gif).
    pub file: String,
}

/// Attachment kinds an extension can turn on.
pub const EXTENSION_ATTACHMENTS: [&str; 2] = ["image", "audio"];
const STICKER_TYPES: [&str; 4] = ["svg", "png", "webp", "gif"];

/// True for a relative path of plain parts, no `..`, no root.
fn plain_relative(p: &str) -> bool {
    let path = Path::new(p.trim());
    !p.trim().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

impl ExtensionSpec {
    /// `files` as a relative path.
    pub fn files_dir(&self) -> Option<PathBuf> {
        self.files.as_deref().map(|f| PathBuf::from(f.trim()))
    }

    fn validate(&self, module_id: &str) -> Result<()> {
        let bad = |what: String| Err(Error::invalid(format!("{module_id}: extension {what}")));
        if !valid_id(&self.extends) || self.extends == module_id {
            return bad(format!(
                "extends `{}` is not another module id",
                self.extends
            ));
        }
        let files = match &self.files {
            Some(f) if plain_relative(f) => Some(PathBuf::from(f.trim())),
            Some(f) => return bad(format!("files `{f}` must be a relative directory")),
            None => None,
        };
        let inside = |p: &str| {
            plain_relative(p)
                && files
                    .as_ref()
                    .is_some_and(|f| Path::new(p.trim()).starts_with(f))
        };
        let mut seen = std::collections::BTreeSet::new();
        for t in &self.themes {
            let id_ok = !t.id.is_empty()
                && t.id.len() <= 32
                && t.id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !id_ok || !seen.insert(t.id.as_str()) {
                return bad(format!(
                    "theme id `{}` must be unique lowercase letters, digits or -",
                    t.id
                ));
            }
            if !inside(&t.css) || !t.css.ends_with(".css") {
                return bad(format!(
                    "theme css `{}` must be a .css file inside `files`",
                    t.css
                ));
            }
            if t.scheme != "dark" && t.scheme != "light" {
                return bad(format!("theme scheme `{}` must be dark or light", t.scheme));
            }
        }
        let mut emoji = std::collections::BTreeSet::new();
        for s in &self.stickers {
            let e = s.emoji.trim();
            if e.is_empty() || e.chars().count() > 8 || e.chars().any(|c| c.is_ascii_alphanumeric())
            {
                return bad(format!("sticker emoji `{e}` must be an emoji"));
            }
            if !emoji.insert(e) {
                return bad(format!("sticker emoji `{e}` is listed twice"));
            }
            let ext = Path::new(&s.file)
                .extension()
                .and_then(|x| x.to_str())
                .map(str::to_ascii_lowercase);
            if !inside(&s.file) || !ext.is_some_and(|x| STICKER_TYPES.contains(&x.as_str())) {
                return bad(format!(
                    "sticker file `{}` must be an svg, png, webp or gif inside `files`",
                    s.file
                ));
            }
        }
        for a in &self.attachments {
            if !EXTENSION_ATTACHMENTS.contains(&a.as_str()) {
                return bad(format!("attachment `{a}` must be image or audio"));
            }
        }
        Ok(())
    }
}

/// UI parts with a fixed route and their own domain setting.
pub const UI_PARTS: [(&str, &str); 3] = [
    ("chat", "/"),
    ("novel", "/novel"),
    ("settings", "/settings"),
];

/// Module ids that cannot be used as a UI route (`/<id>`).
const RESERVED_ROUTES: [&str; 4] = ["v1", "health", "ui", "assets"];

/// `[ui]`: a web UI part. The directory holding `entry` is served as is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiSpec {
    /// `/` (chat), `/novel`, `/settings`, or `/<module id>` for other parts.
    pub route: String,
    /// The part's `index.html`, relative to the module directory and
    /// inside a subdirectory, e.g. `ui/index.html`.
    pub entry: String,
    /// May be served at the root of its own domain.
    #[serde(default)]
    pub standalone: bool,
}

impl UiSpec {
    /// `chat`, `novel` or `settings` for the known routes, else the module id.
    pub fn part(&self, module_id: &str) -> String {
        UI_PARTS
            .iter()
            .find(|(_, r)| *r == self.route)
            .map(|(p, _)| p.to_string())
            .unwrap_or_else(|| module_id.to_string())
    }

    /// `entry` as a relative path.
    pub fn entry_path(&self) -> PathBuf {
        PathBuf::from(self.entry.trim())
    }

    fn validate(&self, module_id: &str) -> Result<()> {
        let route = self.route.as_str();
        let known = UI_PARTS.iter().any(|(_, r)| *r == route);
        let own =
            route.strip_prefix('/') == Some(module_id) && !RESERVED_ROUTES.contains(&module_id);
        if !known && !own {
            return Err(Error::invalid(format!(
                "{module_id}: ui.route `{route}` must be /, /novel, /settings or /{module_id}"
            )));
        }
        let entry = self.entry_path();
        let parts: Vec<Component> = entry.components().collect();
        let clean = parts.len() >= 2 && parts.iter().all(|c| matches!(c, Component::Normal(_)));
        let html = entry
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("html"));
        if !clean || !html {
            return Err(Error::invalid(format!(
                "{module_id}: ui.entry `{}` must be a relative .html file inside a subdirectory, e.g. ui/index.html",
                self.entry
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleMeta {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub version: Version,
    #[serde(default)]
    pub kind: ModuleKind,
    #[serde(default)]
    pub description: String,
    /// Engine versions the module works with.
    #[serde(default = "any_version")]
    pub engine: VersionReq,
    #[serde(default)]
    pub platforms: Vec<String>,
    /// Requested scopes. The key gets the subset a module level key may hold.
    #[serde(default)]
    pub scopes: Vec<Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
}

fn any_version() -> VersionReq {
    VersionReq::STAR
}

impl ModuleMeta {
    /// Requested scopes that a module key may hold. Falls back to the
    /// module defaults when none were requested.
    pub fn granted_scopes(&self) -> Vec<Scope> {
        let allowed = AccessLevel::Module.default_scopes();
        if self.scopes.is_empty() {
            return allowed;
        }
        let mut out: Vec<Scope> = self
            .scopes
            .iter()
            .copied()
            .filter(|s| allowed.contains(s))
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// Program to run. Looked up in the module directory, next to the
    /// `oshi` executable, then on `PATH`.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Extra environment variables. `OSHI_*` variables set by the engine win.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingType {
    String,
    Integer,
    Number,
    Boolean,
    Array,
    Object,
}

impl SettingType {
    pub fn as_str(self) -> &'static str {
        match self {
            SettingType::String => "string",
            SettingType::Integer => "integer",
            SettingType::Number => "number",
            SettingType::Boolean => "boolean",
            SettingType::Array => "array",
            SettingType::Object => "object",
        }
    }

    pub fn accepts(self, v: &Value) -> bool {
        match self {
            SettingType::String => v.is_string(),
            SettingType::Integer => v.is_i64() || v.is_u64(),
            SettingType::Number => v.is_number(),
            SettingType::Boolean => v.is_boolean(),
            SettingType::Array => v.is_array(),
            SettingType::Object => v.is_object(),
        }
    }
}

/// One entry of `[settings.<key>]`. Serialized as-is for the settings form.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingSpec {
    #[serde(rename = "type")]
    pub kind: SettingType,
    /// Masked when shown to admins.
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default)]
    pub description: String,
    /// Allowed values.
    #[serde(default, rename = "enum", skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<Value>>,
    /// Bounds for numbers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
}

impl SettingSpec {
    /// Why `v` does not fit this setting, if it does not.
    pub(crate) fn problem(&self, key: &str, v: &Value) -> Option<String> {
        if !self.kind.accepts(v) {
            return Some(format!("`{key}` must be of type {}", self.kind.as_str()));
        }
        if let Some(opts) = &self.options
            && !opts.contains(v)
        {
            return Some(format!("`{key}` must be one of the listed values"));
        }
        if let Some(n) = v.as_f64()
            && (self.min.is_some_and(|m| n < m) || self.max.is_some_and(|m| n > m))
        {
            return Some(format!("`{key}` is out of range"));
        }
        None
    }

    /// A required value counts as missing when absent, null or an empty string.
    fn is_set(v: Option<&Value>) -> bool {
        match v {
            None | Some(Value::Null) => false,
            Some(Value::String(s)) => !s.trim().is_empty(),
            Some(_) => true,
        }
    }
}

impl Manifest {
    pub fn parse(raw: &str) -> Result<Self> {
        let mut m: Manifest =
            toml::from_str(raw).map_err(|e| Error::invalid(format!("{MANIFEST_FILE}: {e}")))?;
        if m.module.name.trim().is_empty() {
            m.module.name = m.module.id.clone();
        }
        Ok(m)
    }

    /// Reads `<dir>/oshi-module.toml`.
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join(MANIFEST_FILE);
        let raw =
            std::fs::read_to_string(&path).map_err(|e| Error::from(e).context(path.display()))?;
        Self::parse(&raw).map_err(|e| e.context(dir.display()))
    }

    /// Checks the id, the engine requirement, the entry, the UI part and
    /// the settings schema.
    pub fn validate(&self, engine: &Version) -> Result<()> {
        let m = &self.module;
        check_id(&m.id)?;
        if !engine_matches(&m.engine, engine) {
            return Err(Error::conflict(format!(
                "{} {} needs engine {}, this is {engine}",
                m.id, m.version, m.engine
            )));
        }
        match (&self.entry, &self.ui, &self.extension) {
            (None, None, None) => {
                return Err(Error::invalid(format!(
                    "{}: a module needs [entry], [ui] or [extension]",
                    m.id
                )));
            }
            (Some(e), _, _) if e.command.trim().is_empty() => {
                return Err(Error::invalid(format!("{}: entry.command is empty", m.id)));
            }
            (_, Some(_), Some(_)) => {
                return Err(Error::invalid(format!(
                    "{}: an extension adds to another part and has no [ui] of its own",
                    m.id
                )));
            }
            _ => {}
        }
        if let Some(ui) = &self.ui {
            ui.validate(&m.id)?;
        }
        if let Some(x) = &self.extension {
            x.validate(&m.id)?;
        }
        for p in &m.platforms {
            let ok = !p.is_empty()
                && p.len() <= 32
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
            if !ok {
                return Err(Error::invalid(format!(
                    "{}: platform `{p}` must be lowercase letters, digits, _ or -",
                    m.id
                )));
            }
        }
        for (key, spec) in &self.settings {
            let ok_key = !key.is_empty()
                && key.len() <= 64
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.');
            if !ok_key {
                return Err(Error::invalid(format!(
                    "{}: bad setting name `{key}`",
                    m.id
                )));
            }
            if let Some(d) = &spec.default
                && let Some(p) = spec.problem(key, d)
            {
                return Err(Error::invalid(format!("{}: default of {p}", m.id)));
            }
            if let Some(opts) = &spec.options
                && opts.iter().any(|o| !spec.kind.accepts(o))
            {
                return Err(Error::invalid(format!(
                    "{}: enum of `{key}` has values that are not of type {}",
                    m.id,
                    spec.kind.as_str()
                )));
            }
        }
        Ok(())
    }

    /// True when the module runs a process.
    pub fn has_process(&self) -> bool {
        self.entry.is_some()
    }

    /// Strict check of a full settings object: rejects unknown keys and
    /// wrong types, fills defaults and requires every required key.
    pub fn validate_settings(&self, value: &Value) -> Result<Value> {
        self.check_settings(value, true)
    }

    /// Like [`Manifest::validate_settings`]; with `require_all` false,
    /// missing required keys are allowed.
    pub fn check_settings(&self, value: &Value, require_all: bool) -> Result<Value> {
        let empty = Map::new();
        let obj = match value {
            Value::Object(o) => o,
            Value::Null => &empty,
            _ => return Err(Error::invalid("settings must be a JSON object")),
        };
        let mut problems: Vec<String> = Vec::new();
        let unknown: Vec<&str> = obj
            .keys()
            .filter(|k| !self.settings.contains_key(*k))
            .map(String::as_str)
            .collect();
        if !unknown.is_empty() {
            problems.push(format!("unknown settings: {}", unknown.join(", ")));
        }
        let mut out = Map::new();
        let mut missing: Vec<&str> = Vec::new();
        for (key, spec) in &self.settings {
            match obj.get(key) {
                Some(v) if !v.is_null() => match spec.problem(key, v) {
                    None => {
                        out.insert(key.clone(), v.clone());
                    }
                    Some(p) => {
                        problems.push(p);
                        continue;
                    }
                },
                _ => {
                    if let Some(d) = &spec.default {
                        out.insert(key.clone(), d.clone());
                    }
                }
            }
            if require_all && spec.required && !SettingSpec::is_set(out.get(key)) {
                missing.push(key);
            }
        }
        if !missing.is_empty() {
            problems.push(format!("missing required settings: {}", missing.join(", ")));
        }
        if problems.is_empty() {
            Ok(Value::Object(out))
        } else {
            Err(Error::invalid(problems.join("; ")))
        }
    }

    /// Settings as stored, without unknown or mistyped keys, defaults filled.
    /// Never fails; used to show and hand out settings after schema changes.
    pub fn effective_settings(&self, stored: &Value) -> Value {
        let mut out = Map::new();
        for (key, spec) in &self.settings {
            match stored.get(key) {
                Some(v) if !v.is_null() && spec.problem(key, v).is_none() => {
                    out.insert(key.clone(), v.clone());
                }
                _ => {
                    if let Some(d) = &spec.default {
                        out.insert(key.clone(), d.clone());
                    }
                }
            }
        }
        Value::Object(out)
    }

    /// Required keys without a usable value in `stored` (after defaults).
    pub fn missing_required(&self, stored: &Value) -> Vec<String> {
        let eff = self.effective_settings(stored);
        self.settings
            .iter()
            .filter(|(k, s)| s.required && !SettingSpec::is_set(eff.get(k.as_str())))
            .map(|(k, _)| k.clone())
            .collect()
    }
}
