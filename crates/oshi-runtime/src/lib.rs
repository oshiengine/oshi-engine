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

pub mod background;
pub mod bus;
mod inbound;
mod life;
mod prompt;
pub mod scheduler;
pub mod session;
mod stance_pass;
pub mod tools;
mod turn;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use chrono::{DateTime, NaiveDate, Utc};
use oshi_core::config::EngineConfig;
use oshi_core::emotion::EmotionState;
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

pub use inbound::Sender;
pub use oshi_core::message::{Receipt, ReceiptStatus};
pub use oshi_core::module::{ModuleHello, ModuleTool};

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
    pub chat_model: String,
    pub embeddings: bool,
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
}

pub(crate) struct Inner {
    pub cfg: RwLock<EngineConfig>,
    pub paths: DataPaths,
    pub clock: SharedClock,
    pub db: Db,
    pub llm: LlmRouter,
    pub prompts: PromptLibrary,
    pub personality: RwLock<String>,
    pub short: ShortMemory,
    pub long: LongMemory,
    pub profiles: UserProfiles,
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
    pub presence: Mutex<HashMap<Platform, PresenceTrack>>,
    pub background: mpsc::UnboundedSender<BackgroundJob>,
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

impl Engine {
    /// Loads every subsystem from the data directory and starts the loops.
    pub async fn start(paths: DataPaths, cfg: EngineConfig, clock: SharedClock) -> Result<Self> {
        paths.ensure()?;
        let db = Db::open(&paths.database())?;
        let profiles = ProfileSet::load(Some(&paths.model_profiles_dir()))?;
        let llm = LlmRouter::from_config(&cfg.llm, &profiles)?;
        let prompts = PromptLibrary::load(Some(&paths.engine_prompts_dir()));
        let personality = std::fs::read_to_string(paths.personality()).unwrap_or_default();
        let short = ShortMemory::new(&paths, cfg.memory.short_memory_max_chars);
        let user_profiles = UserProfiles::new(&paths, cfg.memory.profile_max_chars);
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
        let inner = Arc::new(Inner {
            cfg: RwLock::new(cfg),
            paths,
            clock: clock.clone(),
            db,
            llm,
            prompts,
            personality: RwLock::new(personality),
            short,
            long,
            profiles: user_profiles,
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
            presence: Mutex::new(HashMap::new()),
            background: bg_tx,
            shutdown,
            started_at: now,
        });
        let engine = Engine { inner };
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

    /// Saves a new config to `oshi.toml` and applies what can change live:
    /// character, life, emotion, memory and user settings. Returns `true`
    /// when other sections changed and need a restart.
    pub fn apply_config(&self, cfg: EngineConfig) -> Result<bool> {
        cfg.validate()?;
        let old = self.config();
        let same = |a: &dyn erased::Section, b: &dyn erased::Section| a.json() == b.json();
        let restart = !same(&old.server, &cfg.server)
            || !same(&old.llm, &cfg.llm)
            || !same(&old.watcher, &cfg.watcher)
            || !same(&old.stance, &cfg.stance)
            || !same(&old.modules, &cfg.modules)
            || !same(&old.updates, &cfg.updates)
            || !same(&old.logging, &cfg.logging);
        oshi_core::paths::write_atomic(&self.inner.paths.config_file(), cfg.to_toml()?.as_bytes())?;
        if let Ok(mut l) = self.inner.life.write() {
            *l = LifeSim::new(cfg.character.clone(), cfg.life.clone());
        }
        if let Ok(mut e) = self.inner.emotion_engine.write() {
            *e = EmotionEngine::new(&cfg.emotion, &cfg.character);
        }
        if let Ok(mut c) = self.inner.cfg.write() {
            *c = cfg;
        }
        Ok(restart)
    }

    pub fn delete_user_profile(&self, user: &UserId) -> Result<()> {
        self.inner.profiles.delete(user)
    }

    pub fn db(&self) -> &Db {
        &self.inner.db
    }

    pub fn events(&self) -> &EventBus {
        &self.inner.bus
    }

    pub fn llm(&self) -> &LlmRouter {
        &self.inner.llm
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
            doing: block.label.clone(),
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
            chat_model: format!(
                "{}/{}",
                self.inner.llm.chat.provider_name, self.inner.llm.chat.model
            ),
            embeddings: self.inner.long.has_embedder(),
        })
    }

    // ---- character --------------------------------------------------------

    pub fn personality(&self) -> String {
        self.inner
            .personality
            .read()
            .map(|p| p.clone())
            .unwrap_or_default()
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
            .unwrap_or_default()
    }

    pub(crate) fn set_emotion_state(&self, state: EmotionState) {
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

    pub fn describe_now(&self) -> String {
        self.life().describe_now(self.now())
    }

    pub fn presence_all(&self) -> Vec<PlatformPresence> {
        let now = self.now();
        let mood = self.emotion();
        let life = self.life();
        self.active_platforms()
            .into_iter()
            .map(|p| {
                let mut state = life.presence(now, p.as_str(), &mood);
                if let Ok(map) = self.inner.presence.lock()
                    && let Some(t) = map.get(&p)
                {
                    state.online = t.online;
                }
                PlatformPresence { platform: p, state }
            })
            .collect()
    }

    /// Platforms served by connected modules, plus always-online ones.
    pub(crate) fn active_platforms(&self) -> Vec<Platform> {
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
        for p in self.config().life.always_online {
            out.push(Platform::new(p));
        }
        out.sort();
        out.dedup();
        out
    }

    pub(crate) fn is_online(&self, platform: &Platform) -> bool {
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

    pub fn user_profile(&self, user: &UserId) -> Result<String> {
        self.inner.profiles.read(user)
    }

    pub fn set_user_profile(&self, user: &UserId, text: &str) -> Result<String> {
        self.inner.profiles.write_manual(user, text)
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
    pub fn feature_enabled(&self, user: &User, name: &str) -> bool {
        let cfg = self.config();
        if user.role == UserRole::Guest {
            return cfg.users.guest_features.iter().any(|f| f == name);
        }
        if let Some(on) = user.features.get(name) {
            return *on;
        }
        if let Some(on) = cfg.users.default_features.get(name) {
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
        if let Ok(mut m) = self.inner.modules.write() {
            m.remove(module_id);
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

    /// A module answered a tool call.
    pub fn tool_result(&self, result: ToolResult) -> Result<()> {
        self.inner.tools.resolve(result)
    }

    pub fn tools(&self) -> Vec<ToolSpec> {
        self.inner.tools.available(&|_| true)
    }
}
