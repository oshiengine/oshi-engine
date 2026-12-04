//! `oshi.toml`. Every section has defaults, so an empty file is valid and
//! `oshi init` only writes what the user chose. Env values go on top, see
//! [`crate::env`].

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::character::CharacterProfile;
use crate::env::{EnvVars, LayeredConfig};
use crate::paths::DataPaths;
use crate::{Error, Result};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineConfig {
    pub server: ServerConfig,
    pub locale: LocaleConfig,
    pub llm: LlmConfig,
    pub character: CharacterProfile,
    pub users: UsersConfig,
    pub auth: AuthConfig,
    pub memory: MemoryConfig,
    pub media: MediaConfig,
    pub calendar: CalendarConfig,
    pub travel: TravelConfig,
    /// Her model in novel mode. `[live2d]` is its old name and still read.
    #[serde(alias = "live2d")]
    pub avatar: AvatarConfig,
    pub emotion: EmotionConfig,
    pub life: LifeConfig,
    pub stance: StanceConfig,
    pub watcher: WatcherConfig,
    pub modules: ModulesConfig,
    pub updates: UpdateConfig,
    pub logging: LoggingConfig,
}

/// Sections that were renamed: the old name is still read as the new one.
pub const LEGACY_SECTIONS: &[(&str, &str)] = &[("live2d", "avatar")];

/// Moves sections with an old name (`[live2d]`) under their new name
/// (`[avatar]`). Keys already under the new name win. True when something moved.
pub fn migrate_legacy_toml(t: &mut toml::Table) -> bool {
    let mut moved = false;
    for (old, new) in LEGACY_SECTIONS {
        let Some(toml::Value::Table(legacy)) = t.remove(*old) else {
            continue;
        };
        moved = true;
        let entry = t
            .entry(new.to_string())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if let toml::Value::Table(cur) = entry {
            for (k, v) in legacy {
                cur.entry(k).or_insert(v);
            }
        }
    }
    moved
}

/// The same for a JSON body of `PUT /v1/settings`. Here the old keys win,
/// because an older client changes them on top of what it read.
pub fn migrate_legacy_json(v: &mut serde_json::Value) {
    let Some(obj) = v.as_object_mut() else {
        return;
    };
    for (old, new) in LEGACY_SECTIONS {
        let Some(serde_json::Value::Object(legacy)) = obj.remove(*old) else {
            continue;
        };
        let entry = obj
            .entry(new.to_string())
            .or_insert_with(|| serde_json::Value::Object(Default::default()));
        if let serde_json::Value::Object(cur) = entry {
            for (k, v) in legacy {
                cur.insert(k, v);
            }
        }
    }
}

impl EngineConfig {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)?;
        let mut t: toml::Table =
            toml::from_str(&raw).map_err(|e| Error::config(format!("{}: {e}", path.display())))?;
        migrate_legacy_toml(&mut t);
        let cfg: Self = toml::Value::Table(t)
            .try_into()
            .map_err(|e: toml::de::Error| {
                Error::config(format!("{}: {}", path.display(), e.message()))
            })?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// `oshi.toml` with the env file and the process environment on top.
    pub fn load_effective(paths: &DataPaths) -> Result<Self> {
        Ok(LayeredConfig::load(paths)?.into_effective())
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn validate(&self) -> Result<()> {
        if self.character.timezone.parse::<chrono_tz::Tz>().is_err() {
            return Err(Error::config(format!(
                "character.timezone `{}` is not an IANA time zone",
                self.character.timezone
            )));
        }
        if let Some(week) = &self.character.week {
            crate::week::validate(week).map_err(|e| Error::config(e.message))?;
        }
        self.server.validate()?;
        self.avatar.validate()?;
        self.travel.validate()?;
        for (name, p) in &self.llm.providers {
            if p.base_url.trim().is_empty() {
                return Err(Error::config(format!(
                    "llm.providers.{name}.base_url is empty"
                )));
            }
        }
        if !self.llm.providers.is_empty()
            && !self.llm.providers.contains_key(&self.llm.chat.provider)
        {
            return Err(Error::config(format!(
                "llm.chat.provider `{}` is not defined in llm.providers",
                self.llm.chat.provider
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// Address the API listens on. Keep it on loopback and put a reverse
    /// proxy in front when exposing it. Read at start only.
    pub bind: String,
    /// Main domain of the UI and the API, used in links and by the web chat module.
    pub public_url: Option<String>,
    /// Optional own domain for the chat part of the UI.
    pub chat_url: Option<String>,
    /// Optional own domain for novel mode.
    pub novel_url: Option<String>,
    /// Optional own domain for the settings UI.
    pub settings_url: Option<String>,
    /// More browser origins allowed to call the API. `*` allows any. The
    /// UI domains above are always allowed.
    pub cors_origins: Vec<String>,
    /// Serve the UI parts of enabled modules: chat at `/`, novel at
    /// `/novel`, settings at `/settings`, or at the root of their own domain.
    pub serve_ui: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:7420".into(),
            public_url: None,
            chat_url: None,
            novel_url: None,
            settings_url: None,
            cors_origins: Vec::new(),
            serve_ui: true,
        }
    }
}

impl ServerConfig {
    fn urls(&self) -> [(&'static str, &Option<String>); 4] {
        [
            ("public_url", &self.public_url),
            ("chat_url", &self.chat_url),
            ("novel_url", &self.novel_url),
            ("settings_url", &self.settings_url),
        ]
    }

    fn validate(&self) -> Result<()> {
        if self.bind.trim().parse::<std::net::SocketAddr>().is_err() {
            return Err(Error::config(format!(
                "server.bind `{}` is not an address like 127.0.0.1:7420",
                self.bind
            )));
        }
        for (key, url) in self.urls() {
            if let Some(u) = url.as_deref().filter(|u| !u.trim().is_empty())
                && origin_of(u).is_none()
            {
                return Err(Error::config(format!(
                    "server.{key} `{u}` is not an http or https URL"
                )));
            }
        }
        for o in &self.cors_origins {
            if o.trim() != "*" && origin_of(o).is_none() {
                return Err(Error::config(format!(
                    "server.cors_origins entry `{o}` is not an http or https origin"
                )));
            }
        }
        Ok(())
    }

    /// Own URL of a UI part (`chat`, `novel`, `settings`), when set.
    pub fn part_url(&self, part: &str) -> Option<&str> {
        let url = match part {
            "chat" => &self.chat_url,
            "novel" => &self.novel_url,
            "settings" => &self.settings_url,
            _ => return None,
        };
        url.as_deref().map(str::trim).filter(|u| !u.is_empty())
    }

    /// `public_url` without a trailing slash, when set.
    pub fn public_base(&self) -> Option<&str> {
        self.public_url
            .as_deref()
            .map(|u| u.trim().trim_end_matches('/'))
            .filter(|u| !u.is_empty())
    }

    /// Host of a part's own domain. `None` when the part has no URL or its
    /// URL is on the same host as `public_url`.
    pub fn own_host(&self, part: &str) -> Option<String> {
        let host = host_of(self.part_url(part)?)?;
        let main = self.public_base().and_then(host_of);
        (main.as_deref() != Some(host.as_str())).then_some(host)
    }

    /// Browser origins allowed to call the API: the UI domains plus
    /// `cors_origins`, normalized. May contain `*`.
    pub fn allowed_origins(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .urls()
            .into_iter()
            .filter_map(|(_, u)| u.as_deref().and_then(origin_of))
            .collect();
        for o in &self.cors_origins {
            match o.trim() {
                "*" => out.push("*".into()),
                other => out.extend(origin_of(other)),
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

/// `scheme://host[:port]` of an http(s) URL, lowercased, default port dropped.
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    let host = match host.rsplit_once('@') {
        Some((_, h)) => h.to_string(),
        None => host,
    };
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    let default_port = if scheme == "https" { ":443" } else { ":80" };
    let host = host.strip_suffix(default_port).unwrap_or(&host).to_string();
    Some(format!("{scheme}://{host}"))
}

/// `host[:port]` of an http(s) URL, lowercased, default port dropped.
pub fn host_of(url: &str) -> Option<String> {
    origin_of(url).and_then(|o| o.split_once("://").map(|(_, h)| h.to_string()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LocaleConfig {
    /// Language for CLI and UI strings.
    pub default: String,
}

impl Default for LocaleConfig {
    fn default() -> Self {
        Self {
            default: "en".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    /// Any server that speaks the OpenAI chat completions API: llama.cpp,
    /// Ollama, vLLM, LM Studio, OpenRouter, OpenAI itself.
    #[default]
    OpenaiCompatible,
    /// Planned.
    Anthropic,
    /// Planned.
    Google,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    pub base_url: String,
    /// Inline key. Prefer `api_key_env`.
    pub api_key: Option<String>,
    /// Environment variable holding the key.
    pub api_key_env: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub timeout_secs: u64,
    /// Parallel requests allowed. Keep 1 for a single local GPU.
    pub max_concurrency: usize,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            kind: ProviderKind::OpenaiCompatible,
            base_url: "http://127.0.0.1:8080/v1".into(),
            api_key: None,
            api_key_env: None,
            headers: BTreeMap::new(),
            timeout_secs: 180,
            max_concurrency: 1,
        }
    }
}

impl ProviderConfig {
    /// The key from `api_key_env` in the process environment, else `api_key`.
    pub fn resolve_api_key(&self) -> Option<String> {
        if let Some(env) = &self.api_key_env
            && let Ok(v) = std::env::var(env)
            && !v.is_empty()
        {
            return Some(v);
        }
        self.api_key.clone().filter(|k| !k.is_empty())
    }

    /// Like [`Self::resolve_api_key`], looking `api_key_env` up in `env`
    /// (process environment plus env file).
    pub fn resolve_api_key_in(&self, env: &EnvVars) -> Option<String> {
        if let Some(name) = &self.api_key_env
            && let Some(v) = env.get(name)
            && !v.is_empty()
        {
            return Some(v.to_string());
        }
        self.api_key.clone().filter(|k| !k.is_empty())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelRoute {
    pub provider: String,
    pub model: String,
    /// Model profile id (see `prompts/models`). Detected from the model name when empty.
    pub profile: Option<String>,
    pub temperature: Option<f32>,
    pub max_output_tokens: Option<u32>,
    /// Overrides the profile's context window.
    pub context_window: Option<u32>,
}

impl Default for ModelRoute {
    fn default() -> Self {
        Self {
            provider: "local".into(),
            model: "default".into(),
            profile: None,
            temperature: None,
            max_output_tokens: None,
            context_window: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EmbeddingRoute {
    pub provider: String,
    pub model: String,
    pub dimensions: Option<usize>,
}

impl Default for EmbeddingRoute {
    fn default() -> Self {
        Self {
            provider: "local".into(),
            model: "nomic-embed-text".into(),
            dimensions: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    pub providers: BTreeMap<String, ProviderConfig>,
    /// Model that speaks as the character.
    pub chat: ModelRoute,
    /// Model for background work (memory, appraisal, stance extraction).
    /// Falls back to `chat`.
    pub background: Option<ModelRoute>,
    /// Embedding model for long memory. Without it recall falls back to keyword search.
    pub embedding: Option<EmbeddingRoute>,
    /// Model that describes photos sent to her. Without it a photo shows as `[photo]`.
    pub vision: Option<ModelRoute>,
    /// Speech-to-text for voice messages (`/audio/transcriptions`).
    pub transcription: Option<TranscriptionRoute>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TranscriptionRoute {
    pub provider: String,
    pub model: String,
    /// Optional language hint (ISO 639-1, e.g. `it`). Detected when empty.
    pub language: Option<String>,
}

impl Default for TranscriptionRoute {
    fn default() -> Self {
        Self {
            provider: "local".into(),
            model: "whisper-1".into(),
            language: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaConfig {
    /// Largest file accepted by `POST /v1/media`, in megabytes.
    pub max_upload_mb: u64,
    /// Days uploaded files are kept. Album photos are never removed; 0 keeps everything.
    pub retention_days: u64,
}

impl Default for MediaConfig {
    fn default() -> Self {
        Self {
            max_upload_mb: 25,
            retention_days: 30,
        }
    }
}

/// Calendars people connect, and her own schedule as a feed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarConfig {
    /// Read connected calendars at all.
    pub enabled: bool,
    /// Minutes between two reads of one calendar.
    pub sync_minutes: u32,
    /// Days ahead and behind kept from each calendar.
    pub days_ahead: u32,
    pub days_back: u32,
    /// Hours ahead she sees in a chat, and how many entries at most.
    pub prompt_hours: u32,
    pub max_in_prompt: usize,
    /// She writes first to ask how something in their calendar went.
    pub follow_ups: bool,
    /// Minutes after the end before she asks, and hours after which she no
    /// longer does.
    pub follow_up_delay_minutes: u32,
    pub follow_up_window_hours: u32,
    /// Also ask about repeating events (gym every Monday).
    pub follow_up_repeating: bool,
    /// Her schedule as a calendar feed: off, busy (times only) or full.
    pub her_feed: HerFeed,
    /// Days ahead in her feed.
    pub feed_days: u32,
    /// Seconds one calendar read may take.
    pub fetch_timeout_secs: u32,
}

impl Default for CalendarConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            sync_minutes: 30,
            days_ahead: 30,
            days_back: 2,
            prompt_hours: 72,
            max_in_prompt: 8,
            follow_ups: true,
            follow_up_delay_minutes: 45,
            follow_up_window_hours: 6,
            follow_up_repeating: false,
            her_feed: HerFeed::Full,
            feed_days: 30,
            fetch_timeout_secs: 20,
        }
    }
}

/// `calendar.her_feed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HerFeed {
    Off,
    /// Only when she is busy, without saying what she does.
    Busy,
    #[default]
    Full,
}

/// Transitous, the public MOTIS server built on OpenStreetMap and open
/// timetables.
pub const TRANSITOUS_URL: &str = "https://api.transitous.org";
/// OpenStreetMap's standard tiles, for the map in the settings UI.
pub const OSM_TILES_URL: &str = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";

/// Places and travel times.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TravelConfig {
    /// Look up routes and addresses at all. Off: only fictional places and
    /// rough guesses from the straight-line distance.
    pub enabled: bool,
    /// A MOTIS 2 server for addresses and routes. Empty: no lookups.
    pub router_url: String,
    /// Let `router_url` be on a private address (a self-hosted MOTIS).
    pub allow_private: bool,
    /// Requests to the router per day, all together.
    pub max_requests_per_day: u32,
    /// Seconds one request may take.
    pub fetch_timeout_secs: u32,
    /// Days a looked-up route is kept.
    pub cache_days: u32,
    /// Map tiles shown in the settings UI, `{z}/{x}/{y}` style. Empty: no map.
    pub map_tiles_url: String,
    /// In novel mode, trips shorter than this many minutes take no time.
    pub novel_min_minutes: u32,
}

impl Default for TravelConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            router_url: TRANSITOUS_URL.into(),
            allow_private: false,
            max_requests_per_day: 300,
            fetch_timeout_secs: 15,
            cache_days: 14,
            map_tiles_url: OSM_TILES_URL.into(),
            novel_min_minutes: 2,
        }
    }
}

impl TravelConfig {
    /// The router address without a trailing `/` or `/api`, when lookups are on.
    pub fn router(&self) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let u = self.router_url.trim().trim_end_matches('/');
        let u = u.strip_suffix("/api").unwrap_or(u);
        (!u.is_empty()).then(|| u.to_string())
    }

    /// The tile host, for the settings UI's content policy.
    pub fn tiles_origin(&self) -> Option<String> {
        let u = self.map_tiles_url.trim();
        if u.is_empty() || !u.starts_with("https://") {
            return None;
        }
        origin_of(u)
    }

    fn validate(&self) -> Result<()> {
        let url = self.router_url.trim();
        if !url.is_empty() && origin_of(url).is_none() {
            return Err(Error::config(format!(
                "travel.router_url `{url}` is not an http or https URL"
            )));
        }
        let tiles = self.map_tiles_url.trim();
        if !tiles.is_empty()
            && (!tiles.starts_with("https://")
                || origin_of(tiles).is_none()
                || !["{z}", "{x}", "{y}"].iter().all(|k| tiles.contains(k)))
        {
            return Err(Error::config(format!(
                "travel.map_tiles_url `{tiles}` must be an https address with {{z}}, {{x}} and {{y}}"
            )));
        }
        if !(1..=120).contains(&self.fetch_timeout_secs) {
            return Err(Error::config(
                "travel.fetch_timeout_secs must be between 1 and 120",
            ));
        }
        Ok(())
    }
}

/// Official download of Cubism Core for Web. The file is proprietary, so
/// the engine never ships it; the owner fetches it once.
pub const CUBISM_CORE_URL: &str =
    "https://cubism.live2d.com/sdk-web/cubismcore/live2dcubismcore.min.js";

/// Her avatar in novel mode (a Live2D or Spine model): the one she uses
/// and how it reacts. Was `[live2d]`, which is still read.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AvatarConfig {
    /// Id of the active avatar (`GET /v1/avatars`). Unset: none.
    pub model: Option<String>,
    /// Size on screen; 1.0 fits the model to the scene height.
    pub scale: f32,
    /// Live2D motion group that plays while nothing else does, unless the
    /// avatar names its own idle.
    pub idle_motion_group: String,
    /// Expression shown for her strongest emotion, e.g. `{ joy = "smile" }`.
    pub emotion_expressions: BTreeMap<String, String>,
    /// Largest unpacked avatar accepted, in megabytes.
    pub max_model_mb: u64,
    /// Where Cubism Core is downloaded from.
    pub core_url: String,
    /// A touch on her avatar reaches her at most this often per person;
    /// the rig still reacts to every one.
    pub touch_cooldown_seconds: u64,
}

impl Default for AvatarConfig {
    fn default() -> Self {
        Self {
            model: None,
            scale: 1.0,
            idle_motion_group: "Idle".into(),
            emotion_expressions: BTreeMap::new(),
            max_model_mb: 100,
            core_url: CUBISM_CORE_URL.into(),
            touch_cooldown_seconds: 20,
        }
    }
}

impl AvatarConfig {
    /// The active avatar id, when one is set.
    pub fn active_model(&self) -> Option<&str> {
        self.model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
    }

    fn validate(&self) -> Result<()> {
        if !(self.scale.is_finite() && (0.1..=5.0).contains(&self.scale)) {
            return Err(Error::config("avatar.scale must be between 0.1 and 5"));
        }
        if let Some(id) = self.active_model()
            && !crate::text::is_slug(id)
        {
            return Err(Error::config(format!(
                "avatar.model `{id}` is not an avatar id (lowercase letters, digits and -)"
            )));
        }
        for key in self.emotion_expressions.keys() {
            if crate::emotion::Emotion::parse(key).is_none() {
                return Err(Error::config(format!(
                    "avatar.emotion_expressions: `{key}` is not an emotion"
                )));
            }
        }
        if self.max_model_mb == 0 {
            return Err(Error::config("avatar.max_model_mb must be at least 1"));
        }
        if self.touch_cooldown_seconds > 3600 {
            return Err(Error::config(
                "avatar.touch_cooldown_seconds must be at most 3600",
            ));
        }
        let url = self.core_url.trim();
        if !url.is_empty() && origin_of(url).is_none() {
            return Err(Error::config(format!(
                "avatar.core_url `{url}` is not an http or https URL"
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UnknownUserPolicy {
    /// Drop messages from people not linked to a user.
    #[default]
    Ignore,
    /// Create a disabled user that an admin can approve.
    Pending,
    /// Create a guest user right away.
    Guest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UsersConfig {
    pub unknown_users: UnknownUserPolicy,
    /// Overrides for feature defaults, e.g. `{ browser = true }`.
    pub default_features: BTreeMap<String, bool>,
    /// Guests get only these features.
    pub guest_features: Vec<String>,
    /// Minutes without input after which an open web chat or novel page
    /// goes idle and stops counting as online.
    pub client_idle_minutes: u32,
}

impl Default for UsersConfig {
    fn default() -> Self {
        Self {
            unknown_users: UnknownUserPolicy::Ignore,
            default_features: BTreeMap::new(),
            guest_features: vec!["chat".into()],
            client_idle_minutes: 10,
        }
    }
}

/// Username and password logins for the web UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthConfig {
    /// Days a login session stays valid.
    pub session_days: u32,
    /// Failed logins allowed per username and per client address within
    /// the window before further attempts are refused.
    pub max_failed_logins: u32,
    pub failed_login_window_minutes: u32,
    /// Who can create their own login from a UI part (the web chat).
    pub signup: SignupMode,
    /// Days an invite code stays valid.
    pub invite_days: u32,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            session_days: 30,
            max_failed_logins: 10,
            failed_login_window_minutes: 15,
            signup: SignupMode::Invite,
            invite_days: 7,
        }
    }
}

/// `auth.signup`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignupMode {
    /// Only admins create logins.
    Off,
    /// With an invite code from an admin. An invite can be for an
    /// existing user, so the login joins their chats and memories.
    #[default]
    Invite,
    /// Anyone. The new user follows `users.unknown_users` (pending waits
    /// for approval; ignore refuses sign-ups).
    Open,
}

impl SignupMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Invite => "invite",
            Self::Open => "open",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryConfig {
    /// Messages from the chat read on activation as fresh context.
    pub fresh_context_messages: usize,
    pub short_memory_max_chars: usize,
    pub profile_max_chars: usize,
    pub recall_top_k: usize,
    /// Minimum similarity for a memory to be recalled automatically.
    pub recall_min_score: f32,
    /// Recall related memories on activation without waiting for a tool call.
    pub auto_recall: bool,
    /// Similarity under which the topic counts as changed.
    pub topic_shift_threshold: f32,
    /// How many recent user messages define the current topic.
    pub topic_window: usize,
    /// Minutes of silence after which the chat session ends.
    pub session_idle_minutes: u64,
    /// Compact when the context reaches this share of the context window.
    pub context_budget_ratio: f32,
    /// Messages kept verbatim after a compaction.
    pub keep_after_compaction: usize,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            fresh_context_messages: 3,
            short_memory_max_chars: 6000,
            profile_max_chars: 4000,
            recall_top_k: 5,
            recall_min_score: 0.35,
            auto_recall: true,
            topic_shift_threshold: 0.42,
            topic_window: 3,
            session_idle_minutes: 30,
            context_budget_ratio: 0.7,
            keep_after_compaction: 4,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EmotionConfig {
    /// Minutes for an emotion to fall halfway back to baseline.
    pub half_life_minutes: f32,
    /// Run an appraisal after each exchange to update emotions.
    pub appraisal: bool,
    /// Resting levels, e.g. `{ joy = 0.3, trust = 0.3 }`.
    pub baseline: BTreeMap<String, f32>,
}

impl Default for EmotionConfig {
    fn default() -> Self {
        let mut baseline = BTreeMap::new();
        baseline.insert("joy".into(), 0.3);
        baseline.insert("trust".into(), 0.3);
        Self {
            half_life_minutes: 90.0,
            appraisal: true,
            baseline,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LifeConfig {
    pub enabled: bool,
    /// Seconds between simulation ticks.
    pub tick_seconds: u64,
    /// Allow spontaneous messages.
    pub initiative: bool,
    pub min_initiative_gap_minutes: u64,
    pub max_initiatives_per_day: u32,
    /// Local hours (`start`, `end`) when users should not be messaged first.
    pub user_quiet_hours: (u8, u8),
    /// Seconds she waits for a reply after saying goodbye before going offline.
    pub goodbye_grace_seconds: u64,
    /// Platforms that ignore presence (always reachable), e.g. the terminal.
    pub always_online: Vec<String>,
    /// Days her past activities are kept; 0 keeps them all.
    pub activity_history_days: u32,
    /// Now and then she plans an event of her own.
    pub events: bool,
    /// Events a week on average at sociability 0.5; more when she is
    /// sociable, fewer when she is not.
    pub events_per_week: f32,
    /// Events she plans at most in seven days.
    pub max_events_per_week: u32,
}

impl Default for LifeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            tick_seconds: 60,
            initiative: true,
            min_initiative_gap_minutes: 120,
            max_initiatives_per_day: 4,
            user_quiet_hours: (23, 8),
            goodbye_grace_seconds: 90,
            always_online: vec!["terminal".into()],
            activity_history_days: 90,
            events: true,
            events_per_week: 2.0,
            max_events_per_week: 4,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StanceConfig {
    pub enabled: bool,
    /// Lock time for a neutral score with a calm mood.
    pub base_lock_minutes: f32,
    pub min_lock_minutes: f32,
    pub max_lock_hours: f32,
    /// Similarity above which a new statement counts as the same as a ledger entry.
    pub match_threshold: f32,
    /// Entries shown in the prompt per turn.
    pub max_in_prompt: usize,
}

impl Default for StanceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            base_lock_minutes: 240.0,
            min_lock_minutes: 20.0,
            max_lock_hours: 24.0 * 14.0,
            match_threshold: 0.8,
            max_in_prompt: 6,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WatcherConfig {
    pub enabled: bool,
    /// Identical tool call attempts before the working context is flushed.
    pub identical_call_flush_at: u32,
    pub max_tool_calls_per_turn: u32,
    pub max_compactions_per_hour: u32,
    pub min_compaction_interval_secs: u64,
    /// Hard cap on a single reply.
    pub max_reply_chars: usize,
    /// A phrase of this many words repeated `repetition_limit` times is a loop.
    pub repetition_ngram: usize,
    pub repetition_limit: usize,
    /// Share of garbage characters that marks output as broken.
    pub artifact_ratio: f32,
    pub autocorrect_tools: bool,
    /// Minimum name similarity for tool name auto-correction.
    pub tool_name_similarity: f64,
    /// Retries after a flush before the turn is abandoned.
    pub max_retries: u32,
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            identical_call_flush_at: 3,
            max_tool_calls_per_turn: 8,
            max_compactions_per_hour: 6,
            min_compaction_interval_secs: 120,
            max_reply_chars: 4000,
            repetition_ngram: 6,
            repetition_limit: 3,
            artifact_ratio: 0.3,
            autocorrect_tools: true,
            tool_name_similarity: 0.75,
            max_retries: 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModulesConfig {
    /// Store index. JSON file listing modules and release artifacts.
    pub registry_url: String,
    /// Update modules on their own. On by default; a release that needs
    /// another core version is never installed automatically.
    pub auto_update: bool,
    /// Seconds a freshly started module has to say hello before it counts as failed.
    pub health_timeout_secs: u64,
    pub restart_backoff_secs: u64,
}

impl Default for ModulesConfig {
    fn default() -> Self {
        Self {
            registry_url:
                "https://raw.githubusercontent.com/oshiengine/oshi-modules/main/index.json".into(),
            auto_update: true,
            health_timeout_secs: 30,
            restart_backoff_secs: 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    pub channel: UpdateChannel,
    /// Install core updates without asking. Off by default.
    pub auto: bool,
    pub check_interval_hours: u64,
    /// GitHub `owner/repo` that publishes engine releases.
    pub github_repo: String,
    /// Backups kept after successful updates.
    pub keep_backups: usize,
    /// Seconds the new version has to report healthy before it is rolled back.
    pub health_timeout_secs: u64,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            channel: UpdateChannel::Stable,
            auto: false,
            check_interval_hours: 12,
            github_repo: "oshiengine/oshi-engine".into(),
            keep_backups: 3,
            health_timeout_secs: 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingConfig {
    /// `tracing` filter, e.g. `info,oshi_runtime=debug`.
    pub level: String,
    /// Also write logs to `<data>/logs`.
    pub file: bool,
    /// Debug mode: record prompts, answers, tool calls and the decisions
    /// of her life and the scheduler. Owner only; holds message text.
    pub debug: bool,
    /// Debug entries older than this are removed.
    pub debug_days: u32,
    /// The debug table and the debug files each keep at most this much;
    /// the oldest entries go first.
    pub debug_max_mb: u64,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: "info".into(),
            file: true,
            debug: false,
            debug_days: 7,
            debug_max_mb: 100,
        }
    }
}
