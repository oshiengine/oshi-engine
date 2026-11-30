//! Model profiles: per-family system prompts, sampling defaults and quirks.
//!
//! Built-in profiles live in `assets/prompts/models/*.toml` and are
//! compiled in. Files in an override directory replace them by `id`, and
//! only the keys they set change.

use std::path::Path;

use oshi_core::config::ModelRoute;
use oshi_core::{Error, Result};
use serde::{Deserialize, Serialize};

/// Model-specific prompt and behaviour settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelProfile {
    pub id: String,
    pub name: String,
    /// Lowercase substrings of the model name that select this profile.
    pub matches: Vec<String>,
    /// Prepended to the system prompt to correct family-specific habits.
    pub system_prompt: String,
    /// The server accepts the `tools` parameter. When false, tools are
    /// described in the prompt and calls are parsed from text.
    pub native_tools: bool,
    /// The chat template accepts a system role. When false, system text is
    /// folded into the first user message.
    pub system_role: bool,
    /// The server accepts `response_format: json_object`.
    pub json_mode: bool,
    pub context_window: u32,
    pub max_output_tokens: u32,
    pub temperature: f32,
    pub top_p: Option<f32>,
    pub stop: Vec<String>,
    /// Remove thinking blocks from replies.
    pub strip_thinking: bool,
    /// Open and close tags of thinking blocks.
    pub thinking_tags: Vec<(String, String)>,
    /// The chat template opens the thinking block in the prompt, so replies
    /// may start inside it without an open tag. Streaming then holds text
    /// back until the close tag, or releases it at the end if none comes.
    pub thinking_prefilled: bool,
    /// The template requires strict user/assistant alternation, so
    /// consecutive messages with the same role are merged.
    pub alternate_roles: bool,
    /// Extra fields merged into the request body (`top_k`, `min_p`, ...).
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for ModelProfile {
    fn default() -> Self {
        Self {
            id: "default".into(),
            name: "Generic model".into(),
            matches: Vec::new(),
            system_prompt: String::new(),
            native_tools: true,
            system_role: true,
            json_mode: false,
            context_window: 8192,
            max_output_tokens: 1024,
            temperature: 0.8,
            top_p: None,
            stop: Vec::new(),
            strip_thinking: true,
            thinking_tags: vec![("<think>".into(), "</think>".into())],
            thinking_prefilled: false,
            alternate_roles: false,
            extra: serde_json::Map::new(),
        }
    }
}

const BUILTIN: &[(&str, &str)] = &[
    (
        "default",
        include_str!("../../../assets/prompts/models/default.toml"),
    ),
    (
        "qwen",
        include_str!("../../../assets/prompts/models/qwen.toml"),
    ),
    (
        "llama",
        include_str!("../../../assets/prompts/models/llama.toml"),
    ),
    (
        "mistral",
        include_str!("../../../assets/prompts/models/mistral.toml"),
    ),
    (
        "mistral-nemo",
        include_str!("../../../assets/prompts/models/mistral-nemo.toml"),
    ),
    (
        "gemma",
        include_str!("../../../assets/prompts/models/gemma.toml"),
    ),
    (
        "deepseek",
        include_str!("../../../assets/prompts/models/deepseek.toml"),
    ),
    (
        "gpt",
        include_str!("../../../assets/prompts/models/gpt.toml"),
    ),
    (
        "claude",
        include_str!("../../../assets/prompts/models/claude.toml"),
    ),
    (
        "gemini",
        include_str!("../../../assets/prompts/models/gemini.toml"),
    ),
];

/// The available profiles, in load order.
#[derive(Debug, Clone)]
pub struct ProfileSet {
    profiles: Vec<ModelProfile>,
    /// Raw tables of the profiles, so overrides can change single keys.
    raw: Vec<(String, toml::Table)>,
}

impl Default for ProfileSet {
    fn default() -> Self {
        Self::builtin()
    }
}

impl ProfileSet {
    /// The profiles shipped with the engine.
    pub fn builtin() -> Self {
        let mut set = Self {
            profiles: Vec::new(),
            raw: Vec::new(),
        };
        for (file, src) in BUILTIN {
            match parse_table(src) {
                Ok(table) => {
                    if let Err(e) = set.insert(table, file) {
                        tracing::error!(profile = file, error = %e, "built-in model profile is invalid");
                    }
                }
                Err(e) => {
                    tracing::error!(profile = file, error = %e, "built-in model profile is invalid")
                }
            }
        }
        if set.get("default").is_none() {
            set.profiles.insert(0, ModelProfile::default());
        }
        set
    }

    /// Built-in profiles plus `<dir>/*.toml`. A file whose `id` matches an
    /// existing profile changes only the keys it sets.
    pub fn load(override_dir: Option<&Path>) -> Result<Self> {
        let mut set = Self::builtin();
        let Some(dir) = override_dir else {
            return Ok(set);
        };
        if !dir.is_dir() {
            return Ok(set);
        }
        let mut files: Vec<_> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "toml") && p.is_file())
            .collect();
        files.sort();
        for path in files {
            let src = std::fs::read_to_string(&path)?;
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("profile")
                .to_string();
            let table = parse_table(&src).map_err(|e| e.context(path.display()))?;
            set.insert(table, &stem)
                .map_err(|e| e.context(path.display()))?;
        }
        Ok(set)
    }

    fn insert(&mut self, mut table: toml::Table, fallback_id: &str) -> Result<()> {
        let id = match table.get("id").and_then(toml::Value::as_str) {
            Some(id) if !id.trim().is_empty() => id.trim().to_string(),
            _ => fallback_id.to_string(),
        };
        table.insert("id".into(), toml::Value::String(id.clone()));
        let merged = match self.raw.iter().find(|(k, _)| *k == id) {
            Some((_, base)) => {
                let mut merged = base.clone();
                merged.extend(table);
                merged
            }
            None => table,
        };
        let mut profile: ModelProfile = toml::Value::Table(merged.clone())
            .try_into()
            .map_err(|e: toml::de::Error| Error::config(format!("model profile `{id}`: {e}")))?;
        profile.matches = profile
            .matches
            .iter()
            .map(|m| m.trim().to_lowercase())
            .filter(|m| !m.is_empty())
            .collect();
        match self.profiles.iter_mut().position(|p| p.id == id) {
            Some(i) => {
                self.profiles[i] = profile;
                if let Some(slot) = self.raw.iter_mut().find(|(k, _)| *k == id) {
                    slot.1 = merged;
                }
            }
            None => {
                self.profiles.push(profile);
                self.raw.push((id, merged));
            }
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&ModelProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn list(&self) -> Vec<&ModelProfile> {
        self.profiles.iter().collect()
    }

    /// Picks the profile for a route and applies the route's overrides.
    ///
    /// An explicit `route.profile` wins. Otherwise the profile with the
    /// longest `matches` substring found in the lowercased model name is
    /// used (ties go to the profile loaded last), then `default`.
    pub fn resolve(&self, route: &ModelRoute) -> ModelProfile {
        let explicit = route
            .profile
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mut profile = explicit
            .and_then(|id| {
                let found = self.get(id);
                if found.is_none() {
                    tracing::warn!(profile = id, model = %route.model, "unknown model profile, detecting from model name");
                }
                found
            })
            .or_else(|| self.detect(&route.model))
            .or_else(|| self.get("default"))
            .cloned()
            .unwrap_or_default();
        if let Some(n) = route.context_window {
            profile.context_window = n;
        }
        if let Some(n) = route.max_output_tokens {
            profile.max_output_tokens = n;
        }
        if let Some(t) = route.temperature {
            profile.temperature = t;
        }
        profile
    }

    fn detect(&self, model: &str) -> Option<&ModelProfile> {
        let model = model.to_lowercase();
        let mut best: Option<(&ModelProfile, usize)> = None;
        for p in &self.profiles {
            let longest = p
                .matches
                .iter()
                .filter(|m| model.contains(m.as_str()))
                .map(String::len)
                .max();
            // On a tie the later profile wins, so new override files beat built-ins.
            if let Some(len) = longest
                && best.is_none_or(|(_, b)| len >= b)
            {
                best = Some((p, len));
            }
        }
        best.map(|(p, _)| p)
    }
}

fn parse_table(src: &str) -> Result<toml::Table> {
    src.parse::<toml::Table>()
        .map_err(|e| Error::config(format!("toml: {e}")))
}
