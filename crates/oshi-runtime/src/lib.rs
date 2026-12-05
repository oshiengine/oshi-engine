//! The conversation engine. It owns every subsystem and runs three loops:
//!
//! - the reply worker, which answers one chat at a time ([`scheduler`]);
//! - the life tick, which moves time forward for her: mood, presence,
//!   goodbyes, spontaneous messages, session expiry ([`life`]);
//! - the background worker, which keeps memory and emotions up to date
//!   without blocking replies ([`background`]).
//!
//! Modules and UIs never call subsystems directly; they go through the
//! methods on [`Engine`], usually via the HTTP API.

pub mod activities;
pub mod avatar;
pub mod background;
pub mod bus;
pub mod calendar;
mod commands;
pub mod contacts;
pub mod debug;
mod forget;
mod inbound;
mod life;
pub mod life_events;
mod link;
mod media;
pub mod novel;
mod prompt;
pub mod scenes;
pub mod scheduler;
pub mod session;
pub mod signing;
mod stance_pass;
pub mod tools;
pub mod travel;
mod turn;
mod user_presence;
pub mod week;
pub mod whereabouts;
mod window;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use chrono::{DateTime, NaiveDate, Utc};
use oshi_core::config::EngineConfig;
use oshi_core::emotion::EmotionState;
use oshi_core::env::{EnvVars, LayeredConfig};
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::feature;
use oshi_core::ids::{ChatId, MemoryId, StanceId, UserId};
use oshi_core::paths::DataPaths;
use oshi_core::platform::Platform;
use oshi_core::prompts::PromptLibrary;
use oshi_core::time::SharedClock;
use oshi_core::tool::{ToolOwner, ToolResult, ToolSpec};
use oshi_core::user::{User, UserRole};
use oshi_core::{Error, Result};
use oshi_emotion::EmotionEngine;
use oshi_life::{DayPlan, LifeSim, PresenceState};
use oshi_llm::{LlmRouter, ProfileSet};
use oshi_memory::{LongMemory, Recalled, ShortMemory, UserProfiles};
use oshi_stance::{Stance, StanceLedger};
use oshi_store::Db;
use oshi_watcher::{IncidentRecord, Watcher};
use serde::Serialize;
use tokio::sync::{mpsc, watch};

pub use forget::Removed;
pub use inbound::Sender;
pub use life::TickReport;
pub use link::{LINK_CODE_MINUTES, LinkCode};
pub use media::{PlatformCaps, plain_av_mime, servable_mime, sniff_mime};
pub use oshi_core::message::{Receipt, ReceiptStatus};
pub use oshi_core::module::{ModuleHealth, ModuleHello, ModuleTool};

use crate::background::BackgroundJob;
use crate::bus::EventBus;
use crate::scheduler::Scheduler;
use crate::session::ChatSession;
use crate::tools::ToolRegistry;

#[derive(Debug, Clone, Serialize)]
pub struct ModuleLink {
    pub hello: ModuleHello,
    pub connected_at: DateTime<Utc>,
}

/// A running module whose service refuses it, as the module reported.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModuleProblem {
    pub module_id: String,
    /// Stable code from `oshi_core::module::reason`, when one was sent.
    pub reason: Option<String>,
    /// The reason in the default locale, or the service's own words.
    pub message: String,
    /// What the service answered, as the module sent it.
    pub detail: Option<String>,
    pub since: DateTime<Utc>,
}

/// Text for a failing module: the localized reason, else the detail.
pub fn module_problem_text(reason: Option<&str>, detail: Option<&str>, locale: &str) -> String {
    let i18n = oshi_i18n::global();
    if let Some(r) = reason {
        let key = format!("engine-module-failing-{}", r.replace('_', "-"));
        let text = i18n.t(Some(locale), &key);
        if text != key {
            return text;
        }
    }
    detail
        .or(reason)
        .map(str::to_string)
        .unwrap_or_else(|| i18n.t(Some(locale), "engine-module-failing"))
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineStatus {
    pub version: String,
    pub started_at: DateTime<Utc>,
    pub now: DateTime<Utc>,
    pub character: String,
    pub emotion: EmotionState,
    pub mood: String,
    pub doing: String,
    pub presence: Vec<PlatformPresence>,
    pub busy: bool,
    pub pending_jobs: usize,
    pub open_sessions: usize,
    pub memories: u64,
    pub modules: Vec<String>,
    /// Connected modules that say their service refuses them.
    pub failing_modules: Vec<ModuleProblem>,
    pub chat_model: String,
    pub embeddings: bool,
}

/// What a config save did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ConfigApplied {
    /// `server.bind` differs from the address the API runs on. It is the
    /// only setting read at start.
    pub restart_required: bool,
    /// Paths set from env that the save tried to change. They keep their
    /// env value.
    pub locked_ignored: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlatformPresence {
    pub platform: Platform,
    #[serde(flatten)]
    pub state: PresenceState,
}

pub(crate) struct PresenceTrack {
    pub online: bool,
    pub until: DateTime<Utc>,
    /// A goodbye was scheduled for this offline transition.
    pub leaving: bool,
    /// She chose to leave (tool) and stays away until this time.
    pub away_until: Option<DateTime<Utc>>,
    /// She answered and stays at the phone until the window ends.
    pub window: Option<window::Window>,
}

pub(crate) struct Inner {
    /// Effective config: `oshi.toml` with env on top.
    pub cfg: RwLock<EngineConfig>,
    /// Every saved config, for parts outside the engine (modules, updater, logging).
    pub cfg_tx: watch::Sender<EngineConfig>,
    /// The file and env layers behind `cfg`.
    pub layers: Mutex<LayeredConfig>,
    /// One save at a time.
    pub save_lock: tokio::sync::Mutex<()>,
    /// `server.bind` at start; the API keeps listening there.
    pub start_bind: String,
    pub paths: DataPaths,
    pub clock: SharedClock,
    pub db: Db,
    /// Swapped when the LLM settings change. Running turns keep their copy.
    pub llm: RwLock<Arc<LlmRouter>>,
    pub prompts: PromptLibrary,
    pub personality: RwLock<String>,
    pub short: ShortMemory,
    pub long: LongMemory,
    pub emotion_engine: RwLock<EmotionEngine>,
    pub emotion: RwLock<EmotionState>,
    pub life: RwLock<LifeSim>,
    pub stances: Mutex<StanceLedger>,
    pub watcher: Watcher,
    pub bus: EventBus,
    pub sessions: Mutex<HashMap<ChatId, ChatSession>>,
    pub scheduler: Scheduler,
    pub tools: ToolRegistry,
    pub modules: RwLock<HashMap<String, ModuleLink>>,
    /// Failing states reported by running modules, by module id.
    pub module_problems: RwLock<HashMap<String, ModuleProblem>>,
    pub presence: Mutex<HashMap<Platform, PresenceTrack>>,
    pub background: mpsc::UnboundedSender<BackgroundJob>,
    /// Attachments being read and link attempts.
    pub media: media::MediaState,
    /// The background worker has a job running or queued.
    pub background_active: std::sync::atomic::AtomicBool,
    /// Platforms of enabled modules without a process, by module id.
    pub ui_platforms: RwLock<HashMap<String, Vec<Platform>>>,
    /// Capabilities and sticker emoji of client platforms, by platform.
    pub client_caps: RwLock<HashMap<String, ClientCaps>>,
    /// A calendar read is running.
    pub calendar_busy: std::sync::atomic::AtomicBool,
    /// Where she and the users are in novel mode.
    pub novel: novel::NovelState,
    /// Route lookups.
    pub travel: travel::TravelState,
    /// Her activities over the day plan.
    pub activities: activities::ActivityState,
    /// Her own events on top of them.
    pub events: life_events::EventState,
    /// Whether the people she talks with are online, per platform.
    pub people: user_presence::PeopleState,
    /// Key for signed file URLs, read once.
    pub signing_key: Mutex<Option<Vec<u8>>>,
    /// Debug mode: the log, its database and files.
    pub debug: debug::DebugState,
    pub shutdown: watch::Sender<bool>,
    pub started_at: DateTime<Utc>,
}

/// Handle to a running engine. Cheap to clone.
#[derive(Clone)]
pub struct Engine {
    pub(crate) inner: Arc<Inner>,
}

mod erased {
    /// Compares config sections through their JSON form.
    pub trait Section {
        fn json(&self) -> serde_json::Value;
    }
    impl<T: serde::Serialize> Section for T {
        fn json(&self) -> serde_json::Value {
            serde_json::to_value(self).unwrap_or_default()
        }
    }
}

const EMOTION_KEY: &str = "emotion.state";
const WATCHER_STATS_KEY: &str = "watcher.correction_stats";

/// Capabilities and sticker emoji of a client platform.
pub type ClientCaps = (Vec<String>, Vec<String>);

/// What she is doing in a block: the label, or the activity and its part.
pub fn doing_label(b: &oshi_life::Block) -> String {
    match &b.planned {
        Some(p) if p.title != b.label => format!("{} · {}", p.title, b.label),
        Some(p) => p.title.clone(),
        None => b.label.clone(),
    }
}

/// See [`Engine::personality_for_prompt`].
pub fn persona_text(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<!--") {
        text.push_str(&rest[..start]);
        rest = match rest[start..].find("-->") {
            Some(end) => &rest[start + end + 3..],
            None => "",
        };
    }
    text.push_str(rest);
    // Keep a heading only when some text follows before the next heading
    // of the same or a higher level.
    let lines: Vec<&str> = text.lines().collect();
    let level = |l: &str| {
        let t = l.trim_start();
        let n = t.chars().take_while(|c| *c == '#').count();
        (n > 0 && t[n..].starts_with(' ')).then_some(n)
    };
    let mut out: Vec<&str> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(n) = level(line) {
            let has_body = lines[i + 1..]
                .iter()
                .take_while(|l| level(l).is_none_or(|m| m > n))
                .any(|l| !l.trim().is_empty() && level(l).is_none());
            if !has_body {
                continue;
            }
        }
        if line.trim().is_empty() && out.last().is_none_or(|l| l.trim().is_empty()) {
            continue;
        }
        out.push(line);
    }
    out.join("\n").trim().to_string()
}

impl Engine {
    /// Loads every subsystem from the data directory and starts the loops.
    /// `cfg` is taken as the whole file layer, with no env overrides.
    pub async fn start(paths: DataPaths, cfg: EngineConfig, clock: SharedClock) -> Result<Self> {
        Self::start_layered(paths, LayeredConfig::from_config(cfg)?, clock).await
    }

    /// Starts from `oshi.toml` with env on top (see [`LayeredConfig::load`]).
    pub async fn start_layered(
        paths: DataPaths,
        layers: LayeredConfig,
        clock: SharedClock,
    ) -> Result<Self> {
        let cfg = layers.effective().clone();
        paths.ensure()?;
        // Models and Cubism Core of before 0.16 are copied to avatars/ and
        // runtimes/; the old folder goes on a later start with no update
        // pending.
        match avatar::migrate_dirs(&paths) {
            Ok(m) => {
                if m.copied > 0 {
                    tracing::info!(n = m.copied, "live2d files copied to avatars and runtimes");
                }
                if m.removed {
                    tracing::info!("old live2d directory removed");
                }
            }
            Err(e) => tracing::warn!(error = %e, "could not copy the live2d directory"),
        }
        let db = Db::open(&paths.database())?;
        let debug = debug::DebugState::start(&paths, clock.clone(), &cfg.logging);
        debug.apply(&cfg, layers.env().vars());
        let profiles = ProfileSet::load(Some(&paths.model_profiles_dir()))?;
        let llm = LlmRouter::from_config_env(&cfg.llm, &profiles, layers.env().vars())?
            .with_debug(debug.log.clone());
        let prompts = PromptLibrary::load(Some(&paths.engine_prompts_dir()));
        let personality = std::fs::read_to_string(paths.personality()).unwrap_or_default();
        let short = ShortMemory::new(&paths, cfg.memory.short_memory_max_chars);
        let long = LongMemory::open(db.clone(), llm.embedding.clone()).await?;
        let emotion_engine = EmotionEngine::new(&cfg.emotion, &cfg.character);
        let now = clock.now();
        let saved: Option<EmotionState> = db
            .call(|c| oshi_store::settings::get(c, EMOTION_KEY))
            .await?;
        let emotion = saved.unwrap_or_else(|| emotion_engine.baseline(now));
        let life = LifeSim::new(cfg.character.clone(), cfg.life.clone());
        let stances = StanceLedger::open(&paths.stances_file(), cfg.stance.clone())?;
        let watcher = Watcher::new(cfg.watcher.clone());
        if let Some(stats) = db
            .call(|c| {
                oshi_store::settings::get::<oshi_watcher::CorrectionStats>(c, WATCHER_STATS_KEY)
            })
            .await?
        {
            watcher.restore_stats(stats);
        }
        let (bg_tx, bg_rx) = mpsc::unbounded_channel();
        let (shutdown, _) = watch::channel(false);
        let (cfg_tx, _) = watch::channel(cfg.clone());
        let start_bind = cfg.server.bind.trim().to_string();
        let inner = Arc::new(Inner {
            cfg: RwLock::new(cfg),
            cfg_tx,
            layers: Mutex::new(layers),
            save_lock: tokio::sync::Mutex::new(()),
            start_bind,
            paths,
            clock: clock.clone(),
            db,
            llm: RwLock::new(Arc::new(llm)),
            prompts,
            personality: RwLock::new(personality),
            short,
            long,
            emotion_engine: RwLock::new(emotion_engine),
            emotion: RwLock::new(emotion),
            life: RwLock::new(life),
            stances: Mutex::new(stances),
            watcher,
            bus: EventBus::new(clock),
            sessions: Mutex::new(HashMap::new()),
            scheduler: Scheduler::new(),
            tools: ToolRegistry::default(),
            modules: RwLock::new(HashMap::new()),
            module_problems: RwLock::new(HashMap::new()),
            presence: Mutex::new(HashMap::new()),
            background: bg_tx,
            media: Default::default(),
            background_active: std::sync::atomic::AtomicBool::new(false),
            ui_platforms: RwLock::new(HashMap::new()),
            client_caps: RwLock::new(HashMap::new()),
            calendar_busy: Default::default(),
            novel: Default::default(),
            travel: Default::default(),
            activities: Default::default(),
            events: Default::default(),
            people: Default::default(),
            signing_key: Mutex::new(None),
            debug,
            shutdown,
            started_at: now,
        });
        let engine = Engine { inner };
        match scenes::seed_defaults(&engine.inner.paths) {
            Ok(0) => {}
            Ok(n) => tracing::info!(n, "default scenes added"),
            Err(e) => tracing::warn!(error = %e, "could not add the default scenes"),
        }
        // Notes files of before contacts; a file that cannot move stays.
        if let Err(e) = engine.migrate_notes().await {
            tracing::warn!(error = %e, "could not move notes into contacts");
        }
        engine.load_activities().await?;
        engine.load_her().await?;
        engine.restore_phone().await?;
        engine.load_presence().await?;
        engine.refresh_calendar_secrets().await;
        tokio::spawn(turn::worker(engine.clone()));
        tokio::spawn(life::ticker(engine.clone()));
        tokio::spawn(background::worker(engine.clone(), bg_rx));
        tracing::info!("engine started");
        Ok(engine)
    }

    pub fn now(&self) -> DateTime<Utc> {
        self.inner.clock.now()
    }

    pub fn config(&self) -> EngineConfig {
        self.inner.cfg.read().map(|c| c.clone()).unwrap_or_default()
    }

    pub fn paths(&self) -> &DataPaths {
        &self.inner.paths
    }

    /// Saves a config and applies it live. Paths set from env keep their
    /// env value and are never written to `oshi.toml`. A config that does
    /// not validate, or an LLM setup that cannot be built, is rejected and
    /// nothing is written. Modules, updates and logging follow through
    /// [`Self::subscribe_config`].
    pub async fn apply_config(&self, desired: EngineConfig) -> Result<ConfigApplied> {
        let _save = self.inner.save_lock.lock().await;
        let (plan, old, vars) = {
            let layers = self
                .inner
                .layers
                .lock()
                .map_err(|_| Error::internal("config lock poisoned"))?;
            (
                layers.plan_save(&desired)?,
                layers.effective().clone(),
                layers.env().vars().clone(),
            )
        };
        let cfg = plan.effective.clone();
        let same = |a: &dyn erased::Section, b: &dyn erased::Section| a.json() == b.json();
        let router = if same(&old.llm, &cfg.llm) {
            None
        } else {
            let profiles = ProfileSet::load(Some(&self.inner.paths.model_profiles_dir()))?;
            Some(self.llm().rebuild(&cfg.llm, &profiles, &vars)?)
        };
        oshi_core::paths::write_atomic(
            &self.inner.paths.config_file(),
            plan.file_toml()?.as_bytes(),
        )?;
        if let Ok(mut layers) = self.inner.layers.lock() {
            layers.commit(&plan);
        }
        if let Ok(mut c) = self.inner.cfg.write() {
            *c = cfg.clone();
        }
        self.inner.debug.apply(&cfg, &vars);

        if let Some(router) = router {
            let embedding = router.embedding.clone();
            if let Ok(mut l) = self.inner.llm.write() {
                *l = Arc::new(router);
            }
            tracing::info!(model = %cfg.llm.chat.model, "llm settings applied");
            match self.inner.long.set_embedder(embedding).await {
                Ok(true) => {
                    tracing::info!("embedding model changed, memories will be embedded again");
                    let _ = self.inner.background.send(BackgroundJob::Backfill);
                }
                Ok(false) => {}
                Err(e) => tracing::warn!(error = %e, "could not reload the memory index"),
            }
        }
        let activities = self.activity_list();
        if let Ok(mut l) = self.inner.life.write() {
            *l = LifeSim::new(cfg.character.clone(), cfg.life.clone()).with_activities(activities);
        }
        if let Ok(mut e) = self.inner.emotion_engine.write() {
            *e = EmotionEngine::new(&cfg.emotion, &cfg.character);
        }
        if !same(&old.watcher, &cfg.watcher) {
            self.inner.watcher.set_config(cfg.watcher.clone());
            if let Ok(mut sessions) = self.inner.sessions.lock() {
                for s in sessions.values_mut() {
                    s.tool_guard.set_config(&cfg.watcher);
                }
            }
        }
        if let Ok(mut l) = self.inner.stances.lock() {
            l.set_config(cfg.stance.clone());
        }
        self.inner
            .short
            .set_max_chars(cfg.memory.short_memory_max_chars);
        let restart_required = cfg.server.bind.trim() != self.inner.start_bind;
        let avatar = !same(&old.avatar, &cfg.avatar);
        let world = !same(&old.character, &cfg.character) || !same(&old.life, &cfg.life);
        self.inner.cfg_tx.send_replace(cfg);
        self.inner.scheduler.wake();
        if avatar {
            self.avatar_changed();
        }
        // Her day may look different now; move her at once.
        if world && let Err(e) = self.novel_sync().await {
            tracing::warn!(error = %e, "novel sync failed");
        }
        Ok(ConfigApplied {
            restart_required,
            locked_ignored: plan.locked_ignored,
        })
    }

    /// Yields the config each time it is saved.
    pub fn subscribe_config(&self) -> watch::Receiver<EngineConfig> {
        self.inner.cfg_tx.subscribe()
    }

    /// Settings set from env, by TOML path, with the variable that sets each.
    pub fn locked_settings(&self) -> std::collections::BTreeMap<String, String> {
        self.inner
            .layers
            .lock()
            .map(|l| l.locked())
            .unwrap_or_default()
    }

    /// Env variables the config was read from: process environment over the env file.
    pub fn env_vars(&self) -> EnvVars {
        self.inner
            .layers
            .lock()
            .map(|l| l.env().vars().clone())
            .unwrap_or_default()
    }

    /// The server section alone, cheaper than [`Self::config`] per request.
    pub fn server_config(&self) -> oshi_core::config::ServerConfig {
        self.inner
            .cfg
            .read()
            .map(|c| c.server.clone())
            .unwrap_or_default()
    }

    pub fn db(&self) -> &Db {
        &self.inner.db
    }

    pub fn events(&self) -> &EventBus {
        &self.inner.bus
    }

    /// The current models. Cheap; a later settings save does not change
    /// the copy already taken.
    pub fn llm(&self) -> Arc<LlmRouter> {
        self.inner
            .llm
            .read()
            .map(|l| l.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    /// Vector space of the long-memory embedder, e.g. `nomic-embed-text`.
    pub fn embedding_space(&self) -> Option<String> {
        self.inner.long.embedding_space()
    }

    /// Stops the loops and saves state.
    pub async fn shutdown(&self) {
        let _ = self.inner.shutdown.send(true);
        self.inner.scheduler.wake();
        if let Err(e) = self.persist_state().await {
            tracing::warn!(error = %e, "could not save state on shutdown");
        }
    }

    pub(crate) fn shutdown_rx(&self) -> watch::Receiver<bool> {
        self.inner.shutdown.subscribe()
    }

    pub(crate) async fn persist_state(&self) -> Result<()> {
        let emotion = self.emotion();
        let stats = self.inner.watcher.stats_snapshot();
        let now = self.now();
        self.inner
            .db
            .call(move |c| {
                oshi_store::settings::set(c, EMOTION_KEY, &emotion, now)?;
                oshi_store::settings::set(c, WATCHER_STATS_KEY, &stats, now)?;
                Ok(())
            })
            .await?;
        if let Ok(ledger) = self.inner.stances.lock() {
            ledger.save()?;
        }
        // Last seen times move without a change of state.
        self.save_presence().await;
        Ok(())
    }

    // ---- status -----------------------------------------------------------

    pub async fn status(&self) -> Result<EngineStatus> {
        let now = self.now();
        let emotion = self.emotion();
        let cfg = self.config();
        let block = self.life().block_at(now);
        let memories = self
            .inner
            .db
            .call(|c| oshi_store::memories::count(c))
            .await?;
        let open_sessions = self.inner.sessions.lock().map(|s| s.len()).unwrap_or(0);
        Ok(EngineStatus {
            version: oshi_core::ENGINE_VERSION.into(),
            started_at: self.inner.started_at,
            now,
            character: cfg.character.name.clone(),
            mood: emotion.describe(),
            emotion,
            doing: doing_label(&block),
            presence: self.presence_all(),
            busy: self.inner.scheduler.is_busy(),
            pending_jobs: self.inner.scheduler.pending().len(),
            open_sessions,
            memories,
            modules: self
                .inner
                .modules
                .read()
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default(),
            failing_modules: self.module_problems(),
            chat_model: {
                let llm = self.llm();
                format!("{}/{}", llm.chat.provider_name, llm.chat.model)
            },
            embeddings: self.inner.long.has_embedder(),
        })
    }

    /// The reply, initiative or goodbye job running now, if any.
    pub fn running_job(&self) -> Option<scheduler::Job> {
        self.inner.scheduler.running()
    }

    /// Whether she counts as online on `platform` right now.
    pub fn online_on(&self, platform: &Platform) -> bool {
        self.is_online(platform)
    }

    // ---- character --------------------------------------------------------

    pub fn personality(&self) -> String {
        self.inner
            .personality
            .read()
            .map(|p| p.clone())
            .unwrap_or_default()
    }

    /// The personality as the model sees it: `<!-- notes -->` removed, and
    /// headings with nothing under them dropped, so the unedited template
    /// sends nothing.
    pub fn personality_for_prompt(&self) -> String {
        persona_text(&self.personality())
    }

    pub fn set_personality(&self, text: &str) -> Result<()> {
        oshi_core::paths::write_atomic(&self.inner.paths.personality(), text.as_bytes())?;
        if let Ok(mut p) = self.inner.personality.write() {
            *p = text.to_string();
        }
        Ok(())
    }

    pub fn emotion(&self) -> EmotionState {
        self.inner
            .emotion
            .read()
            .map(|e| e.clone())
            .unwrap_or_else(|_| EmotionState::neutral(self.now()))
    }

    /// Replaces how she feels. When her strongest emotion changes, admins
    /// get `emotion_changed` and novel clients the mapped expression.
    pub fn set_emotion_state(&self, state: EmotionState) {
        let changed = {
            let Ok(mut e) = self.inner.emotion.write() else {
                return;
            };
            let before = e.dominant().map(|d| d.0);
            *e = state.clone();
            before != state.dominant().map(|d| d.0)
        };
        if changed {
            self.inner.bus.publish(
                Audience::Admin,
                EngineEvent::EmotionChanged {
                    state: state.clone(),
                },
            );
            self.novel_emotion_expression(&state);
        }
        let db = self.inner.db.clone();
        tokio::spawn(async move {
            if let Err(e) = db
                .call(move |c| oshi_store::settings::log_emotion(c, &state))
                .await
            {
                tracing::debug!(error = %e, "emotion log failed");
            }
        });
    }

    pub(crate) fn life(&self) -> LifeSim {
        self.inner
            .life
            .read()
            .map(|l| l.clone())
            .unwrap_or_else(|_| LifeSim::new(Default::default(), Default::default()))
    }

    pub fn day_plan(&self, date: NaiveDate) -> DayPlan {
        self.life().day_plan(date)
    }

    /// "Right now" as she reads it, with the prompt of the block of her
    /// week she is in.
    pub fn describe_now(&self) -> String {
        let life = self.life();
        let now = self.now();
        let mut out = life.describe_now(now);
        if let Some(p) = self.block_prompt(&life, now) {
            out.push('\n');
            out.push_str(&p);
        }
        out
    }

    pub fn presence_all(&self) -> Vec<PlatformPresence> {
        let now = self.now();
        let mood = self.emotion();
        let life = self.life();
        self.active_platforms()
            .into_iter()
            .map(|p| {
                let mut state = life.presence(now, p.as_str(), &mood);
                if novel::is_novel(&p) {
                    state.online = self.is_online(&p);
                } else if let Ok(map) = self.inner.presence.lock()
                    && let Some(t) = map.get(&p)
                {
                    state.online = t.online;
                    if let Some(w) = t.window.as_ref().filter(|w| w.until > now) {
                        state.until = w.until;
                    }
                }
                PlatformPresence { platform: p, state }
            })
            .collect()
    }

    /// Platforms served by connected modules and by enabled UI-only
    /// modules, plus always-online ones.
    pub fn active_platforms(&self) -> Vec<Platform> {
        let mut out: Vec<Platform> = self
            .inner
            .modules
            .read()
            .map(|m| {
                m.values()
                    .flat_map(|l| l.hello.platforms.iter().cloned())
                    .collect()
            })
            .unwrap_or_default();
        if let Ok(ui) = self.inner.ui_platforms.read() {
            out.extend(ui.values().flatten().cloned());
        }
        for p in self.config().life.always_online {
            out.push(Platform::new(p));
        }
        out.sort();
        out.dedup();
        out
    }

    /// Platforms of enabled modules without a process (the novel part,
    /// later the web chat). Their browser clients post as users; the module
    /// manager reports them here whenever modules change.
    pub fn set_ui_platforms(&self, list: Vec<(String, Vec<String>)>) {
        let map: HashMap<String, Vec<Platform>> = list
            .into_iter()
            .map(|(id, ps)| (id, ps.into_iter().map(Platform::new).collect()))
            .collect();
        if let Ok(mut ui) = self.inner.ui_platforms.write() {
            *ui = map;
        }
        self.inner.scheduler.wake();
    }

    /// What browser clients can show besides text, by platform, from the
    /// extensions of their UI module: capabilities and sticker emoji.
    /// Replaces what was set before.
    pub fn set_client_caps(&self, caps: HashMap<String, ClientCaps>) {
        if let Ok(mut m) = self.inner.client_caps.write() {
            *m = caps;
        }
    }

    /// Platforms of enabled UI-only modules, by module id.
    pub fn ui_platforms(&self) -> HashMap<String, Vec<Platform>> {
        self.inner
            .ui_platforms
            .read()
            .map(|m| m.clone())
            .unwrap_or_default()
    }

    /// Whether messages on `platform` come from browser clients signed in
    /// as a user rather than from a module process.
    pub fn is_client_platform(&self, platform: &Platform) -> bool {
        novel::is_novel(platform)
            || self
                .inner
                .ui_platforms
                .read()
                .is_ok_and(|m| m.values().any(|ps| ps.contains(platform)))
    }

    pub(crate) fn is_online(&self, platform: &Platform) -> bool {
        // Novel mode: online while she is somewhere in the shared world and awake.
        if novel::is_novel(platform) {
            return self.her_scene().is_some() && !self.her_asleep(self.now());
        }
        if self.is_always_online(platform) {
            return true;
        }
        self.inner
            .presence
            .lock()
            .map(|m| m.get(platform).is_some_and(|t| t.online))
            .unwrap_or(false)
    }

    pub(crate) fn is_always_online(&self, platform: &Platform) -> bool {
        self.config()
            .life
            .always_online
            .iter()
            .any(|p| p.eq_ignore_ascii_case(platform.as_str()))
            || !self.config().life.enabled
    }

    // ---- memory -----------------------------------------------------------

    pub fn short_memory(&self) -> Result<String> {
        self.inner.short.read()
    }

    pub fn set_short_memory(&self, text: &str) -> Result<String> {
        self.inner.short.write_manual(text)
    }

    /// The notes files from before contacts, for leftovers and copies.
    pub(crate) fn legacy_notes(&self) -> UserProfiles {
        UserProfiles::new(&self.inner.paths, self.config().memory.profile_max_chars)
    }

    pub async fn recall(
        &self,
        query: &str,
        user: Option<UserId>,
        k: usize,
    ) -> Result<Vec<Recalled>> {
        let cfg = self.config();
        self.inner
            .long
            .recall(
                query,
                user,
                k,
                cfg.memory.recall_min_score * 0.5,
                self.now(),
            )
            .await
    }

    pub async fn memories(
        &self,
        q: oshi_store::MemoryQuery,
    ) -> Result<Vec<oshi_store::MemoryRecord>> {
        self.inner.long.list(q).await
    }

    pub async fn forget(&self, id: MemoryId) -> Result<bool> {
        self.inner.long.forget(id).await
    }

    // ---- stances ----------------------------------------------------------

    pub fn stances(&self, user: Option<UserId>) -> Vec<Stance> {
        self.inner
            .stances
            .lock()
            .map(|l| {
                l.entries()
                    .iter()
                    .filter(|s| user.is_none() || s.user_id == user)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn delete_stance(&self, id: StanceId) -> Result<bool> {
        let mut l = self
            .inner
            .stances
            .lock()
            .map_err(|_| Error::internal("stance ledger lock poisoned"))?;
        let removed = l.remove(id);
        if removed {
            l.save()?;
        }
        Ok(removed)
    }

    // ---- watcher ----------------------------------------------------------

    pub fn incidents(&self, limit: usize) -> Vec<IncidentRecord> {
        self.inner.watcher.recent(limit)
    }

    pub(crate) fn record_incident(&self, incident: oshi_watcher::Incident, chat: Option<ChatId>) {
        let now = self.now();
        let kind = incident.kind.as_str().to_string();
        let detail = incident.detail.clone();
        tracing::warn!(kind = %kind, detail = %detail, "watcher incident");
        if let Some(d) = self.inner.debug.log.when_on() {
            d.record(
                oshi_core::debug::kind::INCIDENT,
                None,
                chat,
                format!("{kind}: {detail}"),
                serde_json::json!({ "kind": kind, "detail": detail }),
            );
        }
        self.inner.watcher.record(incident, chat, now);
        self.inner.bus.publish(
            Audience::Admin,
            EngineEvent::WatcherIncident {
                kind: kind.clone(),
                detail: detail.clone(),
                chat_id: chat,
            },
        );
        let db = self.inner.db.clone();
        tokio::spawn(async move {
            let _ = db
                .call(move |c| oshi_store::incidents::insert(c, &kind, &detail, chat, now))
                .await;
        });
    }

    // ---- users and features -----------------------------------------------

    /// Whether a feature is on for a user: per-user override, then config
    /// defaults, then built-in and module defaults. Guests only get the
    /// guest list.
    /// Old names (`live2d` for `avatar`) count as the new one.
    pub fn feature_enabled(&self, user: &User, name: &str) -> bool {
        let cfg = self.config();
        let names = feature::names_of(name);
        let name = names[0];
        if user.role == UserRole::Guest {
            return cfg
                .users
                .guest_features
                .iter()
                .any(|f| feature::canonical(f) == name);
        }
        if let Some(on) = names.iter().find_map(|n| user.features.get(*n)) {
            return *on;
        }
        if let Some(on) = names
            .iter()
            .find_map(|n| cfg.users.default_features.get(*n))
        {
            return *on;
        }
        if let Some((_, on)) = feature::BUILTIN.iter().find(|(f, _)| *f == name) {
            return *on;
        }
        self.inner
            .modules
            .read()
            .ok()
            .and_then(|m| {
                m.values()
                    .flat_map(|l| l.hello.features.iter())
                    .find(|(f, _)| f == name)
                    .map(|(_, on)| *on)
            })
            .unwrap_or(false)
    }

    /// Every known feature with its effective state for this user.
    pub fn features_of(&self, user: &User) -> Vec<(String, bool)> {
        let mut names: Vec<String> = feature::BUILTIN
            .iter()
            .map(|(f, _)| f.to_string())
            .collect();
        if let Ok(m) = self.inner.modules.read() {
            for l in m.values() {
                for (f, _) in &l.hello.features {
                    names.push(f.clone());
                }
            }
        }
        names.sort();
        names.dedup();
        names
            .into_iter()
            .map(|n| {
                let on = self.feature_enabled(user, &n);
                (n, on)
            })
            .collect()
    }

    // ---- modules ----------------------------------------------------------

    pub fn register_module(&self, hello: ModuleHello) {
        let id = hello.module_id.clone();
        let tools: Vec<ToolSpec> = hello
            .tools
            .iter()
            .map(|t| ToolSpec {
                name: t.name.clone(),
                description: t.description.clone(),
                parameters: t.parameters.clone(),
                owner: ToolOwner::Module(id.clone()),
                feature: t.feature.clone(),
            })
            .collect();
        self.inner.tools.set_module_tools(&id, tools);
        if let Ok(mut m) = self.inner.modules.write() {
            m.insert(
                id.clone(),
                ModuleLink {
                    hello,
                    connected_at: self.now(),
                },
            );
        }
        self.inner.bus.publish(
            Audience::Admin,
            EngineEvent::ModuleStatus {
                module_id: id,
                status: "connected".into(),
                detail: None,
            },
        );
        self.inner.scheduler.wake();
    }

    pub fn unregister_module(&self, module_id: &str) {
        self.inner.tools.remove_module(module_id);
        let gone = self
            .inner
            .modules
            .write()
            .ok()
            .and_then(|mut m| m.remove(module_id));
        // What it reported about people there is no longer known.
        if let Some(link) = gone {
            self.forget_reported(&link.hello.platforms);
        }
        // A new process reports again if the problem is still there.
        if let Ok(mut p) = self.inner.module_problems.write() {
            p.remove(module_id);
        }
        self.inner.bus.publish(
            Audience::Admin,
            EngineEvent::ModuleStatus {
                module_id: module_id.into(),
                status: "disconnected".into(),
                detail: None,
            },
        );
    }

    pub fn modules(&self) -> Vec<ModuleLink> {
        self.inner
            .modules
            .read()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Records what a running module says about its service. A failing
    /// state stays until the module reports ok or its process stops.
    /// Changes go out as `module_status` events (`failing`, `recovered`).
    pub fn set_module_health(
        &self,
        module_id: &str,
        health: ModuleHealth,
    ) -> Option<ModuleProblem> {
        let now = self.now();
        let locale = self.config().locale.default;
        let failing = health.is_failing();
        // Codes look like `token_conflict`; anything else is not a code.
        let reason = health.reason.filter(|r| {
            !r.is_empty()
                && r.len() <= 40
                && r.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        });
        let detail = health
            .detail
            .map(|d| {
                oshi_core::text::truncate_chars(
                    &d.split_whitespace().collect::<Vec<_>>().join(" "),
                    300,
                )
            })
            .filter(|d| !d.is_empty());
        let (current, change) = {
            let Ok(mut map) = self.inner.module_problems.write() else {
                return None;
            };
            if !failing {
                let gone = map.remove(module_id).is_some();
                (None, gone.then_some(("recovered", None)))
            } else {
                let message = module_problem_text(reason.as_deref(), detail.as_deref(), &locale);
                let new = map.get(module_id).is_none_or(|p| p.reason != reason);
                let since = map.get(module_id).filter(|_| !new).map_or(now, |p| p.since);
                let p = ModuleProblem {
                    module_id: module_id.to_string(),
                    reason,
                    message: message.clone(),
                    detail,
                    since,
                };
                map.insert(module_id.to_string(), p.clone());
                (Some(p), new.then_some(("failing", Some(message))))
            }
        };
        if let Some((status, detail)) = change {
            match &detail {
                Some(d) => {
                    tracing::warn!(module = module_id, detail = %d, "module reports a failing service")
                }
                None => tracing::info!(module = module_id, "module service works again"),
            }
            self.inner.bus.publish(
                Audience::Admin,
                EngineEvent::ModuleStatus {
                    module_id: module_id.into(),
                    status: status.into(),
                    detail,
                },
            );
        }
        current
    }

    /// Modules whose service refuses them, by id.
    pub fn module_problems(&self) -> Vec<ModuleProblem> {
        let mut list: Vec<ModuleProblem> = self
            .inner
            .module_problems
            .read()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        list.sort_by(|a, b| a.module_id.cmp(&b.module_id));
        list
    }

    /// A module answered a tool call.
    pub fn tool_result(&self, result: ToolResult) -> Result<()> {
        self.inner.tools.resolve(result)
    }

    pub fn tools(&self) -> Vec<ToolSpec> {
        self.inner.tools.available(&|_| true)
    }
}
