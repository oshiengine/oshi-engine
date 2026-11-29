//! `oshi-module.toml`, the file every module ships at its root.

use std::collections::BTreeMap;
use std::path::Path;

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
    pub entry: Entry,
    #[serde(default)]
    pub settings: BTreeMap<String, SettingSpec>,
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
}

impl SettingSpec {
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

    /// Checks the id, the engine requirement, the entry and the settings schema.
    pub fn validate(&self, engine: &Version) -> Result<()> {
        let m = &self.module;
        check_id(&m.id)?;
        if !engine_matches(&m.engine, engine) {
            return Err(Error::conflict(format!(
                "{} {} needs engine {}, this is {engine}",
                m.id, m.version, m.engine
            )));
        }
        if self.entry.command.trim().is_empty() {
            return Err(Error::invalid(format!("{}: entry.command is empty", m.id)));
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
                && !spec.kind.accepts(d)
            {
                return Err(Error::invalid(format!(
                    "{}: default of `{key}` is not of type {}",
                    m.id,
                    spec.kind.as_str()
                )));
            }
        }
        Ok(())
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
                Some(v) if !v.is_null() => {
                    if spec.kind.accepts(v) {
                        out.insert(key.clone(), v.clone());
                    } else {
                        problems.push(format!("`{key}` must be of type {}", spec.kind.as_str()));
                        continue;
                    }
                }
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
                Some(v) if !v.is_null() && spec.kind.accepts(v) => {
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
