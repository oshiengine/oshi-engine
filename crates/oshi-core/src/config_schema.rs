//! Type hints for every key of [`crate::config::EngineConfig`], so the
//! settings UI can draw a form without knowing the config types.
//!
//! Keys are dotted TOML paths. Map keys are written as `*`, e.g.
//! `llm.providers.*.base_url`. Sections and maps have entries too, so a
//! form knows which tables are optional and which take free keys.
//!
//! Add an entry here when a key is added to the config. The harness
//! checks that every key of a filled-in config has one.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::emotion::Emotion;
use crate::feature;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    Bool,
    Int,
    Float,
    String,
    /// One of `options`.
    Enum,
    /// Array of `item`; `len` when the length is fixed.
    List,
    /// Table with free keys; children are listed under `<path>.*`.
    Map,
    /// Table with fixed keys.
    Section,
    /// `HH:MM`
    Time,
    /// `YYYY-MM-DD`
    Date,
}

/// Schema of one key.
#[derive(Debug, Clone, Serialize)]
pub struct Field {
    #[serde(rename = "type")]
    pub kind: FieldType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// Item schema of a list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<Box<Field>>,
    /// Fixed length of a list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub len: Option<usize>,
    /// Keys a map usually takes; others are allowed unless noted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<String>>,
    /// `seconds`, `minutes`, `hours`, `days`, `megabytes`, `characters`, `tokens`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<&'static str>,
    /// Text format: `url`, `origin`, `address`, `timezone`, `locale`,
    /// `language`, `provider`, `profile`, `env_var`, `repo`, `log_filter`,
    /// `avatar` (an avatar id), `week` (blocks of her week, `crate::week::WeekBlock`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<&'static str>,
    /// The value may be null (unset).
    #[serde(skip_serializing_if = "is_false")]
    pub optional: bool,
    /// Masked as `••••` in `GET /v1/settings`; send `••••` back to keep it.
    #[serde(skip_serializing_if = "is_false")]
    pub secret: bool,
    /// Read at start only; a change needs a restart.
    #[serde(skip_serializing_if = "is_false")]
    pub restart: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Field {
    pub fn new(kind: FieldType) -> Self {
        Self {
            kind,
            options: None,
            min: None,
            max: None,
            item: None,
            len: None,
            keys: None,
            unit: None,
            format: None,
            optional: false,
            secret: false,
            restart: false,
        }
    }

    fn range(mut self, min: f64, max: f64) -> Self {
        self.min = Some(min);
        self.max = Some(max);
        self
    }

    fn min(mut self, min: f64) -> Self {
        self.min = Some(min);
        self
    }

    fn unit(mut self, unit: &'static str) -> Self {
        self.unit = Some(unit);
        self
    }

    fn format(mut self, format: &'static str) -> Self {
        self.format = Some(format);
        self
    }

    fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    fn restart(mut self) -> Self {
        self.restart = true;
        self
    }

    fn len(mut self, n: usize) -> Self {
        self.len = Some(n);
        self
    }

    fn keys(mut self, keys: Vec<String>) -> Self {
        self.keys = Some(keys);
        self
    }
}

fn boolean() -> Field {
    Field::new(FieldType::Bool)
}
fn int() -> Field {
    Field::new(FieldType::Int).min(0.0)
}
fn float() -> Field {
    Field::new(FieldType::Float)
}
fn ratio() -> Field {
    float().range(0.0, 1.0)
}
fn text() -> Field {
    Field::new(FieldType::String)
}
fn one_of(options: &[&str]) -> Field {
    let mut f = Field::new(FieldType::Enum);
    f.options = Some(options.iter().map(|s| s.to_string()).collect());
    f
}
fn list(item: Field) -> Field {
    let mut f = Field::new(FieldType::List);
    f.item = Some(Box::new(item));
    f
}
fn map() -> Field {
    Field::new(FieldType::Map)
}
fn section() -> Field {
    Field::new(FieldType::Section)
}

struct Schema(BTreeMap<String, Field>);

impl Schema {
    fn add(&mut self, path: &str, f: Field) {
        self.0.insert(path.to_string(), f);
    }

    fn model_route(&mut self, at: &str, optional: bool) {
        let s = if optional {
            section().optional()
        } else {
            section()
        };
        self.add(at, s);
        self.add(&format!("{at}.provider"), text().format("provider"));
        self.add(&format!("{at}.model"), text());
        self.add(
            &format!("{at}.profile"),
            text().format("profile").optional(),
        );
        self.add(
            &format!("{at}.temperature"),
            float().range(0.0, 2.0).optional(),
        );
        self.add(
            &format!("{at}.max_output_tokens"),
            int().min(1.0).unit("tokens").optional(),
        );
        self.add(
            &format!("{at}.context_window"),
            int().min(1.0).unit("tokens").optional(),
        );
    }
}

/// Schema of every setting, by dotted path.
pub fn settings_schema() -> BTreeMap<String, Field> {
    let mut s = Schema(BTreeMap::new());
    let url = || text().format("url");

    s.add("server", section());
    s.add("server.bind", text().format("address").restart());
    for k in ["public_url", "chat_url", "novel_url", "settings_url"] {
        s.add(&format!("server.{k}"), url().optional());
    }
    s.add("server.cors_origins", list(text().format("origin")));
    s.add("server.serve_ui", boolean());

    s.add("locale", section());
    s.add("locale.default", text().format("locale"));

    s.add("llm", section());
    s.add("llm.providers", map());
    s.add("llm.providers.*", section());
    s.add(
        "llm.providers.*.kind",
        one_of(&["openai-compatible", "anthropic", "google"]),
    );
    s.add("llm.providers.*.base_url", url());
    s.add("llm.providers.*.api_key", text().secret().optional());
    s.add(
        "llm.providers.*.api_key_env",
        text().format("env_var").optional(),
    );
    s.add("llm.providers.*.headers", map());
    s.add("llm.providers.*.headers.*", text());
    s.add(
        "llm.providers.*.timeout_secs",
        int().min(1.0).unit("seconds"),
    );
    s.add("llm.providers.*.max_concurrency", int().min(1.0));
    s.model_route("llm.chat", false);
    s.model_route("llm.background", true);
    s.model_route("llm.vision", true);
    s.add("llm.embedding", section().optional());
    s.add("llm.embedding.provider", text().format("provider"));
    s.add("llm.embedding.model", text());
    s.add("llm.embedding.dimensions", int().min(1.0).optional());
    s.add("llm.transcription", section().optional());
    s.add("llm.transcription.provider", text().format("provider"));
    s.add("llm.transcription.model", text());
    s.add(
        "llm.transcription.language",
        text().format("language").optional(),
    );

    s.add("character", section());
    s.add("character.name", text());
    s.add(
        "character.birth_date",
        Field::new(FieldType::Date).optional(),
    );
    s.add("character.age", int().range(0.0, 150.0).optional());
    s.add("character.gender", text().optional());
    s.add("character.timezone", text().format("timezone"));
    s.add("character.occupation", section());
    s.add(
        "character.occupation.kind",
        one_of(&[
            "student",
            "office",
            "remote",
            "shift",
            "freelance",
            "creative",
            "unemployed",
        ]),
    );
    s.add("character.occupation.title", text());
    s.add(
        "character.occupation.work_days",
        list(one_of(&["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"])),
    );
    s.add("character.occupation.start", Field::new(FieldType::Time));
    s.add("character.occupation.end", Field::new(FieldType::Time));
    s.add(
        "character.occupation.commute_minutes",
        int().unit("minutes"),
    );
    s.add("character.occupation.phone_at_work", ratio());
    s.add(
        "character.chronotype",
        one_of(&["early", "intermediate", "night"]),
    );
    s.add("character.sociability", ratio());
    s.add("character.stubbornness", ratio());
    s.add("character.volatility", ratio());
    s.add("character.preferred_platforms", list(text()));
    s.add("character.hobbies", list(text()));
    s.add("character.travel", section());
    for k in ["bike", "car", "motorbike", "transit_pass"] {
        s.add(&format!("character.travel.{k}"), boolean());
    }
    s.add("character.seed", int());
    // Her week; the Character view edits it, see `crate::week`.
    s.add("character.week", list(section()).format("week").optional());

    s.add("users", section());
    s.add(
        "users.unknown_users",
        one_of(&["ignore", "pending", "guest"]),
    );
    let features: Vec<String> = feature::BUILTIN
        .iter()
        .map(|(f, _)| f.to_string())
        .collect();
    s.add("users.default_features", map().keys(features));
    s.add("users.default_features.*", boolean());
    s.add("users.guest_features", list(text()));
    s.add(
        "users.client_idle_minutes",
        int().range(1.0, 1440.0).unit("minutes"),
    );

    s.add("auth", section());
    s.add("auth.session_days", int().range(1.0, 3650.0).unit("days"));
    s.add("auth.max_failed_logins", int().min(1.0));
    s.add(
        "auth.failed_login_window_minutes",
        int().min(1.0).unit("minutes"),
    );
    s.add("auth.signup", one_of(&["off", "invite", "open"]));
    s.add("auth.invite_days", int().range(1.0, 365.0).unit("days"));

    s.add("memory", section());
    s.add("memory.fresh_context_messages", int());
    s.add(
        "memory.short_memory_max_chars",
        int().min(100.0).unit("characters"),
    );
    s.add(
        "memory.profile_max_chars",
        int().min(100.0).unit("characters"),
    );
    s.add("memory.recall_top_k", int().range(1.0, 50.0));
    s.add("memory.recall_min_score", ratio());
    s.add("memory.auto_recall", boolean());
    s.add("memory.topic_shift_threshold", ratio());
    s.add("memory.topic_window", int().min(1.0));
    s.add(
        "memory.session_idle_minutes",
        int().min(1.0).unit("minutes"),
    );
    s.add("memory.context_budget_ratio", float().range(0.1, 1.0));
    s.add("memory.keep_after_compaction", int());

    s.add("calendar", section());
    s.add("calendar.enabled", boolean());
    s.add(
        "calendar.sync_minutes",
        int().range(5.0, 1440.0).unit("minutes"),
    );
    s.add("calendar.days_ahead", int().range(1.0, 365.0).unit("days"));
    s.add("calendar.days_back", int().range(0.0, 30.0).unit("days"));
    s.add(
        "calendar.prompt_hours",
        int().range(0.0, 336.0).unit("hours"),
    );
    s.add("calendar.max_in_prompt", int().range(0.0, 50.0));
    s.add("calendar.follow_ups", boolean());
    s.add(
        "calendar.follow_up_delay_minutes",
        int().range(0.0, 1440.0).unit("minutes"),
    );
    s.add(
        "calendar.follow_up_window_hours",
        int().range(1.0, 72.0).unit("hours"),
    );
    s.add("calendar.follow_up_repeating", boolean());
    s.add("calendar.her_feed", one_of(&["off", "busy", "full"]));
    s.add("calendar.feed_days", int().range(1.0, 365.0).unit("days"));
    s.add(
        "calendar.fetch_timeout_secs",
        int().range(5.0, 120.0).unit("seconds"),
    );

    s.add("travel", section());
    s.add("travel.enabled", boolean());
    s.add("travel.router_url", url());
    s.add("travel.allow_private", boolean());
    s.add("travel.max_requests_per_day", int().range(0.0, 100_000.0));
    s.add(
        "travel.fetch_timeout_secs",
        int().range(1.0, 120.0).unit("seconds"),
    );
    s.add("travel.cache_days", int().range(0.0, 365.0).unit("days"));
    s.add("travel.map_tiles_url", url());
    s.add(
        "travel.novel_min_minutes",
        int().range(0.0, 1440.0).unit("minutes"),
    );

    s.add("media", section());
    s.add("media.max_upload_mb", int().min(1.0).unit("megabytes"));
    s.add("media.retention_days", int().unit("days"));

    let emotions: Vec<String> = Emotion::ALL
        .iter()
        .map(|e| e.as_str().to_string())
        .collect();
    s.add("avatar", section());
    s.add("avatar.model", text().format("avatar").optional());
    s.add("avatar.scale", float().range(0.1, 5.0));
    s.add("avatar.idle_motion_group", text());
    s.add("avatar.emotion_expressions", map().keys(emotions.clone()));
    s.add("avatar.emotion_expressions.*", text());
    s.add("avatar.max_model_mb", int().min(1.0).unit("megabytes"));
    s.add("avatar.core_url", url());
    s.add(
        "avatar.touch_cooldown_seconds",
        int().range(0.0, 3600.0).unit("seconds"),
    );

    s.add("emotion", section());
    s.add(
        "emotion.half_life_minutes",
        float().min(1.0).unit("minutes"),
    );
    s.add("emotion.appraisal", boolean());
    s.add("emotion.baseline", map().keys(emotions));
    s.add("emotion.baseline.*", ratio());

    s.add("life", section());
    s.add("life.enabled", boolean());
    s.add("life.tick_seconds", int().min(1.0).unit("seconds"));
    s.add("life.initiative", boolean());
    s.add("life.min_initiative_gap_minutes", int().unit("minutes"));
    s.add("life.max_initiatives_per_day", int());
    s.add(
        "life.user_quiet_hours",
        list(int().range(0.0, 23.0).unit("hours")).len(2),
    );
    s.add("life.goodbye_grace_seconds", int().unit("seconds"));
    s.add("life.always_online", list(text()));
    s.add("life.activity_history_days", int().min(0.0).unit("days"));
    s.add("life.events", boolean());
    s.add(
        "life.events_per_week",
        float().range(0.0, 14.0).unit("per_week"),
    );
    s.add(
        "life.max_events_per_week",
        int().range(0.0, 14.0).unit("per_week"),
    );

    s.add("stance", section());
    s.add("stance.enabled", boolean());
    s.add("stance.base_lock_minutes", float().min(0.0).unit("minutes"));
    s.add("stance.min_lock_minutes", float().min(0.0).unit("minutes"));
    s.add("stance.max_lock_hours", float().min(0.0).unit("hours"));
    s.add("stance.match_threshold", ratio());
    s.add("stance.max_in_prompt", int());

    s.add("watcher", section());
    s.add("watcher.enabled", boolean());
    s.add("watcher.identical_call_flush_at", int().min(1.0));
    s.add("watcher.max_tool_calls_per_turn", int().min(1.0));
    s.add("watcher.max_compactions_per_hour", int());
    s.add(
        "watcher.min_compaction_interval_secs",
        int().unit("seconds"),
    );
    s.add("watcher.max_reply_chars", int().min(1.0).unit("characters"));
    s.add("watcher.repetition_ngram", int().min(1.0));
    s.add("watcher.repetition_limit", int().min(1.0));
    s.add("watcher.artifact_ratio", ratio());
    s.add("watcher.autocorrect_tools", boolean());
    s.add("watcher.tool_name_similarity", ratio());
    s.add("watcher.max_retries", int());

    s.add("modules", section());
    s.add("modules.registry_url", url());
    s.add("modules.auto_update", boolean());
    s.add(
        "modules.health_timeout_secs",
        int().min(1.0).unit("seconds"),
    );
    s.add("modules.restart_backoff_secs", int().unit("seconds"));

    s.add("updates", section());
    s.add("updates.channel", one_of(&["stable", "beta"]));
    s.add("updates.auto", boolean());
    s.add("updates.check_interval_hours", int().min(1.0).unit("hours"));
    s.add("updates.github_repo", text().format("repo"));
    s.add("updates.keep_backups", int());
    s.add(
        "updates.health_timeout_secs",
        int().min(1.0).unit("seconds"),
    );

    s.add("logging", section());
    s.add("logging.level", text().format("log_filter"));
    s.add("logging.file", boolean());
    s.add("logging.debug", boolean());
    s.add("logging.debug_days", int().range(1.0, 365.0).unit("days"));
    s.add(
        "logging.debug_max_mb",
        int().range(1.0, 100_000.0).unit("megabytes"),
    );
    s.0
}
