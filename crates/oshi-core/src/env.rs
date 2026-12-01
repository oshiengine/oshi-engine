//! Env file and `OSHI_*` overrides on top of `oshi.toml`.
//!
//! Every setting has an env name: `OSHI_` + its TOML path in capitals with
//! `__` between levels, so `llm.chat.model` is `OSHI_LLM__CHAT__MODEL`.
//! Env wins over `oshi.toml`, which wins over the defaults.
//!
//! On bare metal the env file (`OSHI_ENV_FILE`, default `<data>/.env`) is
//! read into a map, and the process environment wins over it. The process
//! environment itself is never changed.
//!
//! A path set from env is locked. Saving keeps the file's own value there,
//! so env values never end up in `oshi.toml`.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::config::{EngineConfig, LEGACY_SECTIONS};
use crate::paths::DataPaths;
use crate::{Error, Result};

/// Variable that names the env file.
pub const ENV_FILE_VAR: &str = "OSHI_ENV_FILE";

/// Short env names for deployment settings.
pub const SHORT_NAMES: &[(&str, &str)] = &[
    ("OSHI_BIND", "server.bind"),
    ("OSHI_PUBLIC_URL", "server.public_url"),
    ("OSHI_CHAT_URL", "server.chat_url"),
    ("OSHI_NOVEL_URL", "server.novel_url"),
    ("OSHI_SETTINGS_URL", "server.settings_url"),
];

/// `OSHI_*` variables that are not settings.
const NOT_SETTINGS: &[&str] = &[
    "OSHI_HOME",
    ENV_FILE_VAR,
    "OSHI_INSTALL_MODULES",
    "OSHI_API_URL",
    "OSHI_API_KEY",
    "OSHI_MODULE_ID",
    "OSHI_MODULE_DATA",
    "OSHI_URL",
    "OSHI_KEY",
    "OSHI_AUTO_INIT",
    "OSHI_BUNDLED_STORE",
    "OSHI_CORE_DIR",
    // Read by the compose files, not by the engine.
    "OSHI_IMAGE_TAG",
];
/// `OSHI_MODULE_<ID>__<KEY>` are module settings, see [`module_settings`].
const NOT_SETTING_PREFIXES: &[&str] = &["OSHI_LIVE_", MODULE_PREFIX];

const MODULE_PREFIX: &str = "OSHI_MODULE_";

/// Env name of a module setting: `telegram`, `bot_token` ->
/// `OSHI_MODULE_TELEGRAM__BOT_TOKEN`. A `-` in the id becomes `_`.
pub fn module_env_name(module_id: &str, key: &str) -> String {
    format!(
        "{MODULE_PREFIX}{}__{}",
        module_id.replace('-', "_").to_ascii_uppercase(),
        key.to_ascii_uppercase()
    )
}

/// Module settings set in env for `module_id`: key, variable and raw value.
/// The module manifest decides how a value is read.
pub fn module_settings(vars: &EnvVars, module_id: &str) -> Vec<(String, String, String)> {
    let want = module_id.replace('-', "_").to_ascii_uppercase();
    vars.iter()
        .filter_map(|(var, raw)| {
            let rest = var.strip_prefix(MODULE_PREFIX)?;
            let (id, key) = rest.split_once("__")?;
            (id == want && !key.is_empty())
                .then(|| (key.to_ascii_lowercase(), var.to_string(), raw.to_string()))
        })
        .collect()
}

/// Reads a module setting value as TOML when it parses, else as text.
pub fn parse_module_value(raw: &str) -> Option<Value> {
    parse_value(raw)
}

/// Section order used when writing `oshi.toml`.
const SECTION_ORDER: &[&str] = &[
    "server",
    "locale",
    "llm",
    "character",
    "users",
    "auth",
    "memory",
    "media",
    "calendar",
    "travel",
    "avatar",
    "emotion",
    "life",
    "stance",
    "watcher",
    "modules",
    "updates",
    "logging",
];

/// Env name of a TOML path: `llm.chat.model` -> `OSHI_LLM__CHAT__MODEL`.
pub fn env_name(path: &str) -> String {
    let parts: Vec<String> = path.split('.').map(|p| p.to_ascii_uppercase()).collect();
    format!("OSHI_{}", parts.join("__"))
}

enum Name {
    Setting(String),
    Skip,
    Unknown,
}

fn classify(var: &str) -> Name {
    let Some(rest) = var.strip_prefix("OSHI_") else {
        return Name::Skip;
    };
    if NOT_SETTINGS.contains(&var) || NOT_SETTING_PREFIXES.iter().any(|p| var.starts_with(p)) {
        return Name::Skip;
    }
    if let Some((_, path)) = SHORT_NAMES.iter().find(|(n, _)| *n == var) {
        return Name::Setting((*path).to_string());
    }
    if !rest.contains("__") {
        return Name::Unknown;
    }
    let mut parts: Vec<String> = rest.split("__").map(|p| p.to_ascii_lowercase()).collect();
    if parts.iter().any(|p| p.is_empty()) {
        return Name::Unknown;
    }
    // `OSHI_LIVE2D__*` is the old name of `OSHI_AVATAR__*`.
    if let Some((_, new)) = LEGACY_SECTIONS.iter().find(|(old, _)| *old == parts[0]) {
        parts[0] = new.to_string();
    }
    Name::Setting(parts.join("."))
}

/// Whether a variable uses an old section name, like `OSHI_LIVE2D__MODEL`.
fn is_legacy(var: &str) -> bool {
    LEGACY_SECTIONS
        .iter()
        .any(|(old, _)| var.starts_with(&format!("OSHI_{}__", old.to_ascii_uppercase())))
}

/// TOML path an env variable sets, or `None` when it is not a setting.
pub fn setting_path(var: &str) -> Option<String> {
    match classify(var) {
        Name::Setting(p) => Some(p),
        Name::Skip | Name::Unknown => None,
    }
}

// ---- env file ---------------------------------------------------------------

/// Parses an env file: `KEY=VALUE` lines, `#` comments, an optional
/// `export ` prefix, and values in single or double quotes.
pub fn parse_dotenv(text: &str) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((key, raw)) = line.split_once('=') else {
            return Err(Error::config(format!("line {n}: expected KEY=VALUE")));
        };
        let key = key.trim();
        if !valid_key(key) {
            return Err(Error::config(format!(
                "line {n}: `{key}` is not a valid variable name"
            )));
        }
        let value =
            dotenv_value(raw.trim()).map_err(|m| Error::config(format!("line {n}: {m}")))?;
        out.push((key.to_string(), value));
    }
    Ok(out)
}

fn valid_key(k: &str) -> bool {
    let mut chars = k.chars();
    matches!(chars.next(), Some(c) if c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

fn dotenv_value(raw: &str) -> std::result::Result<String, &'static str> {
    let only_comment = |rest: &str| {
        let r = rest.trim();
        r.is_empty() || r.starts_with('#')
    };
    if let Some(body) = raw.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = body.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' if only_comment(&body[i + 1..]) => return Ok(out),
                '"' => return Err("text after the closing quote"),
                '\\' => match chars.next() {
                    Some((_, 'n')) => out.push('\n'),
                    Some((_, 't')) => out.push('\t'),
                    Some((_, 'r')) => out.push('\r'),
                    Some((_, other)) => out.push(other),
                    None => break,
                },
                c => out.push(c),
            }
        }
        return Err("unclosed double quote");
    }
    if let Some(body) = raw.strip_prefix('\'') {
        let Some(end) = body.find('\'') else {
            return Err("unclosed single quote");
        };
        if !only_comment(&body[end + 1..]) {
            return Err("text after the closing quote");
        }
        return Ok(body[..end].to_string());
    }
    // Unquoted: `#` after a space starts a comment.
    let bytes = raw.as_bytes();
    let end = raw
        .char_indices()
        .find(|(i, c)| *c == '#' && *i > 0 && bytes[i - 1].is_ascii_whitespace())
        .map(|(i, _)| i)
        .unwrap_or(raw.len());
    Ok(raw[..end].trim_end().to_string())
}

/// Env file for a data directory: the value of `OSHI_ENV_FILE`, else `<data>/.env`.
pub fn env_file_path(paths: &DataPaths, env_file_var: Option<&str>) -> PathBuf {
    match env_file_var.map(str::trim).filter(|v| !v.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => paths.env_file(),
    }
}

/// Hash of a file's contents, `None` when it cannot be read. Used to notice
/// env file changes.
pub fn file_fingerprint(path: &Path) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    Some(h.finish())
}

/// Variables the config reads: the process environment over the env file.
#[derive(Debug, Clone, Default)]
pub struct EnvVars {
    vars: BTreeMap<String, String>,
    file: Option<PathBuf>,
}

impl EnvVars {
    pub fn from_pairs<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Self {
            vars: pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            file: None,
        }
    }

    /// The process environment. Variables that are not UTF-8 are skipped.
    pub fn process() -> Self {
        Self::from_pairs(
            std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))),
        )
    }

    /// The process environment over the env file of `paths`.
    pub fn load(paths: &DataPaths) -> Result<Self> {
        let process = Self::process();
        let file = env_file_path(paths, process.get(ENV_FILE_VAR));
        process.over_file(&file)
    }

    /// Adds the variables of `file` that are not set yet. A missing file is fine.
    pub fn over_file(mut self, file: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(self),
            Err(e) => return Err(Error::config(format!("{}: {e}", file.display()))),
        };
        let pairs = parse_dotenv(&text).map_err(|e| e.context(file.display()))?;
        for (k, v) in pairs {
            self.vars.entry(k).or_insert(v);
        }
        self.file = Some(file.to_path_buf());
        Ok(self)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars.get(key).map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.vars.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// The env file that was read, if there was one.
    pub fn env_file(&self) -> Option<&Path> {
        self.file.as_deref()
    }
}

// ---- overrides --------------------------------------------------------------

#[derive(Debug, Clone)]
struct Override {
    path: Vec<String>,
    dotted: String,
    var: String,
    value: Value,
}

/// The `OSHI_*` settings found in [`EnvVars`], checked against the config types.
#[derive(Debug, Clone)]
pub struct EnvLayer {
    vars: EnvVars,
    overrides: Vec<Override>,
    warnings: Vec<EnvWarning>,
}

/// An `OSHI_*` variable that is not a setting. It is ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvWarning {
    pub var: String,
    /// The TOML path it would set, when the name has one.
    pub path: Option<String>,
}

impl Default for EnvLayer {
    fn default() -> Self {
        Self::none()
    }
}

/// Reads a value as TOML when it parses, e.g. `8`, `true`, `[23, 8]`.
fn parse_value(raw: &str) -> Option<Value> {
    let mut t: Table = toml::from_str(&format!("v = {raw}")).ok()?;
    if t.len() != 1 {
        return None;
    }
    t.remove("v")
}

fn set_path(t: &mut Table, path: &[String], value: Value) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut cur = t;
    for key in parents {
        let entry = cur
            .entry(key.clone())
            .or_insert_with(|| Value::Table(Table::new()));
        if !entry.is_table() {
            *entry = Value::Table(Table::new());
        }
        let Value::Table(next) = entry else {
            return;
        };
        cur = next;
    }
    cur.insert(last.clone(), value);
}

fn get_path<'a>(t: &'a Table, path: &[String]) -> Option<&'a Value> {
    let (last, parents) = path.split_last()?;
    let mut cur = t;
    for key in parents {
        cur = cur.get(key)?.as_table()?;
    }
    cur.get(last)
}

/// True when a parent of `path` is a plain value, e.g. `server.bind.x`.
fn blocked(base: &Table, path: &[String]) -> bool {
    let mut cur = base;
    for key in &path[..path.len().saturating_sub(1)] {
        match cur.get(key) {
            Some(Value::Table(t)) => cur = t,
            Some(_) => return true,
            None => return false,
        }
    }
    false
}

fn to_config(t: Table) -> std::result::Result<EngineConfig, toml::de::Error> {
    Value::Table(t).try_into()
}

/// The file table with every default filled in. Env values go on top of
/// this, so `OSHI_EMOTION__BASELINE__JOY` changes one key of the default
/// map instead of replacing the map.
fn with_defaults(file: &Table) -> Result<Table> {
    let cfg = to_config(file.clone())
        .map_err(|e| Error::config(format!("oshi.toml: {}", e.message())))?;
    Ok(Table::try_from(&cfg)?)
}

impl EnvLayer {
    /// No overrides. `api_key_env` lookups still see the process environment.
    pub fn none() -> Self {
        Self {
            vars: EnvVars::process(),
            overrides: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// Reads the settings in `vars` on top of the `oshi.toml` table `file`.
    /// Unknown paths are skipped with a warning; a value that does not fit
    /// its setting is an error that names the variable.
    pub fn build(vars: EnvVars, file: &Table) -> Result<Self> {
        let base = with_defaults(file)?;
        let mut warnings = Vec::new();
        // Path -> (variable, raw value). The long name wins over a short one.
        let mut found: BTreeMap<String, (String, String)> = BTreeMap::new();
        for (var, raw) in vars.iter() {
            match classify(var) {
                Name::Skip => {}
                Name::Unknown => warnings.push(EnvWarning {
                    var: var.to_string(),
                    path: None,
                }),
                Name::Setting(path) => {
                    // Short and old names give way to the long current one.
                    let weak = SHORT_NAMES.iter().any(|(n, _)| *n == var) || is_legacy(var);
                    let taken_by_strong = found.get(&path).is_some_and(|(v, _)| {
                        !(SHORT_NAMES.iter().any(|(n, _)| n == v) || is_legacy(v))
                    });
                    if weak && taken_by_strong {
                        continue;
                    }
                    found.insert(path, (var.to_string(), raw.to_string()));
                }
            }
        }
        // Parents first, so a whole table and a key inside it combine.
        let mut list: Vec<(String, String, String)> =
            found.into_iter().map(|(p, (v, r))| (p, v, r)).collect();
        list.sort_by_key(|(p, _, _)| p.matches('.').count());

        let mut overrides = Vec::new();
        for (dotted, var, raw) in list {
            let path: Vec<String> = dotted.split('.').map(str::to_string).collect();
            if blocked(&base, &path) {
                warnings.push(EnvWarning {
                    var,
                    path: Some(dotted),
                });
                continue;
            }
            let mut tries = Vec::new();
            if let Some(v) = parse_value(&raw) {
                tries.push(v);
            }
            if !matches!(tries.first(), Some(Value::String(s)) if *s == raw) {
                tries.push(Value::String(raw.clone()));
            }
            let mut error = String::new();
            let mut outcome = None;
            for value in tries {
                let mut t = base.clone();
                set_path(&mut t, &path, value.clone());
                match to_config(t) {
                    Ok(cfg) => {
                        // Unknown keys are dropped by serde, so they are
                        // missing after a round trip.
                        let back = Table::try_from(&cfg)?;
                        outcome = Some(get_path(&back, &path).is_some().then_some(value));
                        break;
                    }
                    Err(e) => error = e.message().trim().to_string(),
                }
            }
            match outcome {
                Some(Some(value)) => overrides.push(Override {
                    path,
                    dotted,
                    var,
                    value,
                }),
                Some(None) => warnings.push(EnvWarning {
                    var,
                    path: Some(dotted),
                }),
                None => {
                    return Err(Error::config(format!(
                        "{var}: not a valid value for {dotted}: {error}"
                    )));
                }
            }
        }
        Ok(Self {
            vars,
            overrides,
            warnings,
        })
    }

    pub fn vars(&self) -> &EnvVars {
        &self.vars
    }

    /// Variables that look like settings but are not, for the log.
    pub fn warnings(&self) -> &[EnvWarning] {
        &self.warnings
    }

    /// Locked TOML paths and the variable that sets each one.
    pub fn locked(&self) -> BTreeMap<String, String> {
        self.overrides
            .iter()
            .map(|o| (o.dotted.clone(), o.var.clone()))
            .collect()
    }

    /// Whether `path` is set from env, itself or through a parent table.
    pub fn is_locked(&self, path: &str) -> bool {
        self.overrides.iter().any(|o| {
            path == o.dotted
                || path
                    .strip_prefix(o.dotted.as_str())
                    .is_some_and(|r| r.starts_with('.'))
        })
    }

    fn has_locked_below(&self, path: &str) -> bool {
        self.overrides.iter().any(|o| {
            o.dotted
                .strip_prefix(path)
                .is_some_and(|r| r.starts_with('.'))
        })
    }

    /// Writes the env values into a config table.
    pub fn apply(&self, table: &mut Table) {
        for o in &self.overrides {
            set_path(table, &o.path, o.value.clone());
        }
    }

    /// The config of a file table with env on top, validated.
    pub fn effective(&self, file: &Table) -> Result<EngineConfig> {
        let mut t = with_defaults(file)?;
        self.apply(&mut t);
        let cfg = to_config(t).map_err(|e| Error::config(format!("config: {}", e.message())))?;
        cfg.validate().map_err(|e| self.blame(e))?;
        Ok(cfg)
    }

    /// Adds the variable to an error about a locked path.
    fn blame(&self, mut e: Error) -> Error {
        if let Some(o) = self
            .overrides
            .iter()
            .filter(|o| e.message.contains(o.dotted.as_str()))
            .max_by_key(|o| o.dotted.len())
        {
            e.message = format!("{} (set by {})", e.message, o.var);
        }
        e
    }
}

// ---- layered config ---------------------------------------------------------

/// What `oshi.toml` holds, the env layer on top of it, and the result.
#[derive(Debug, Clone)]
pub struct LayeredConfig {
    file: Table,
    env: EnvLayer,
    effective: EngineConfig,
}

/// Outcome of [`LayeredConfig::plan_save`]. Nothing is written yet.
#[derive(Debug, Clone)]
pub struct SavePlan {
    /// New contents of `oshi.toml`.
    pub file: Table,
    /// The config after the save: the new file with env on top.
    pub effective: EngineConfig,
    /// Locked paths the save tried to change. They keep their env value.
    pub locked_ignored: Vec<String>,
}

impl SavePlan {
    pub fn file_toml(&self) -> Result<String> {
        table_to_toml(&self.file)
    }
}

/// The table in a config file, empty when the file does not exist.
pub fn read_table(path: &Path) -> Result<Table> {
    let raw = match std::fs::read_to_string(path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Table::new()),
        Err(e) => return Err(Error::from(e).context(path.display())),
    };
    let mut t = toml::from_str::<Table>(&raw)
        .map_err(|e| Error::config(format!("{}: {e}", path.display())))?;
    if crate::config::migrate_legacy_toml(&mut t) {
        // `[live2d]` is read as `[avatar]`; the next save writes the new name.
        to_config(t.clone())
            .map_err(|e| Error::config(format!("{}: {}", path.display(), e.message())))?;
    } else {
        // The typed parse of the text: its errors point at the line.
        toml::from_str::<EngineConfig>(&raw)
            .map_err(|e| Error::config(format!("{}: {e}", path.display())))?;
    }
    Ok(t)
}

/// Serializes a config table with the sections in their usual order.
pub fn table_to_toml(t: &Table) -> Result<String> {
    let mut plain = Table::new();
    let mut sections: Vec<(&String, &Value)> = Vec::new();
    for (k, v) in t {
        if v.is_table() {
            sections.push((k, v));
        } else {
            plain.insert(k.clone(), v.clone());
        }
    }
    let rank = |k: &str| {
        SECTION_ORDER
            .iter()
            .position(|s| *s == k)
            .unwrap_or(SECTION_ORDER.len())
    };
    sections.sort_by(|a, b| rank(a.0).cmp(&rank(b.0)).then(a.0.cmp(b.0)));
    let mut parts = Vec::new();
    if !plain.is_empty() {
        parts.push(toml::to_string_pretty(&plain)?);
    }
    for (k, v) in sections {
        let mut one = Table::new();
        one.insert(k.clone(), v.clone());
        parts.push(toml::to_string_pretty(&one)?);
    }
    Ok(parts.join("\n"))
}

/// Copies the changes from `cur` to `want` into `file`, skipping locked paths.
fn patch(
    file: &mut Table,
    cur: &Table,
    want: &Table,
    prefix: &str,
    env: &EnvLayer,
    ignored: &mut Vec<String>,
) {
    let empty = Table::new();
    let mut keys: Vec<&String> = cur.keys().chain(want.keys()).collect();
    keys.sort();
    keys.dedup();
    for key in keys {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        let (c, w) = (cur.get(key), want.get(key));
        if c == w {
            continue;
        }
        if env.is_locked(&path) {
            ignored.push(path);
            continue;
        }
        let both_tables = matches!((c, w), (Some(Value::Table(_)), Some(Value::Table(_))));
        if both_tables || env.has_locked_below(&path) {
            let ct = c.and_then(Value::as_table).unwrap_or(&empty);
            let wt = w.and_then(Value::as_table).unwrap_or(&empty);
            let existed = file.contains_key(key);
            let entry = file
                .entry(key.clone())
                .or_insert_with(|| Value::Table(Table::new()));
            if !entry.is_table() {
                *entry = Value::Table(Table::new());
            }
            let remove = match entry {
                Value::Table(sub) => {
                    patch(sub, ct, wt, &path, env, ignored);
                    sub.is_empty() && (!existed || w.is_none())
                }
                _ => false,
            };
            if remove {
                file.remove(key);
            }
            continue;
        }
        match w {
            Some(v) => {
                file.insert(key.clone(), v.clone());
            }
            None => {
                file.remove(key);
            }
        }
    }
}

impl LayeredConfig {
    /// `oshi.toml` of `paths` with the env file and process environment on top.
    pub fn load(paths: &DataPaths) -> Result<Self> {
        Self::load_with(&paths.config_file(), EnvVars::load(paths)?)
    }

    pub fn load_with(config_file: &Path, vars: EnvVars) -> Result<Self> {
        Self::from_parts(read_table(config_file)?, vars)
    }

    pub fn from_parts(file: Table, vars: EnvVars) -> Result<Self> {
        let env = EnvLayer::build(vars, &file)?;
        let effective = env.effective(&file)?;
        Ok(Self {
            file,
            env,
            effective,
        })
    }

    /// A config built in code. It is the whole file layer; no env overrides.
    pub fn from_config(cfg: EngineConfig) -> Result<Self> {
        Ok(Self {
            file: Table::try_from(&cfg)?,
            env: EnvLayer::none(),
            effective: cfg,
        })
    }

    pub fn file(&self) -> &Table {
        &self.file
    }

    pub fn env(&self) -> &EnvLayer {
        &self.env
    }

    pub fn effective(&self) -> &EngineConfig {
        &self.effective
    }

    pub fn into_effective(self) -> EngineConfig {
        self.effective
    }

    pub fn locked(&self) -> BTreeMap<String, String> {
        self.env.locked()
    }

    /// Works out what saving `desired` means: the next `oshi.toml` (only
    /// what changed, never an env value) and the config that results.
    pub fn plan_save(&self, desired: &EngineConfig) -> Result<SavePlan> {
        let cur = Table::try_from(&self.effective)?;
        let want = Table::try_from(desired)?;
        let mut file = self.file.clone();
        let mut locked_ignored = Vec::new();
        patch(&mut file, &cur, &want, "", &self.env, &mut locked_ignored);
        let effective = self.env.effective(&file)?;
        Ok(SavePlan {
            file,
            effective,
            locked_ignored,
        })
    }

    /// Takes over a plan after its file was written.
    pub fn commit(&mut self, plan: &SavePlan) {
        self.file = plan.file.clone();
        self.effective = plan.effective.clone();
    }
}
