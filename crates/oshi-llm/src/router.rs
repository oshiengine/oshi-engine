//! Builds model handles from `[llm]` config.

use std::collections::BTreeMap;
use std::sync::Arc;

use oshi_core::config::{LlmConfig, ModelRoute, ProviderConfig, ProviderKind};
use oshi_core::debug::DebugLog;
use oshi_core::env::EnvVars;
use oshi_core::{Error, Result};

use crate::handle::{EmbeddingHandle, ModelHandle, TranscriptionHandle};
use crate::openai::OpenAiCompatible;
use crate::profile::ProfileSet;
use crate::provider::{ChatProvider, TranscriptionProvider};
use crate::traced::{Traced, TracedStt};

/// A built provider client and what it was built from.
#[derive(Clone)]
struct Client {
    cfg: ProviderConfig,
    api_key: Option<String>,
    provider: Arc<OpenAiCompatible>,
}

/// The models the engine talks to.
#[derive(Clone)]
pub struct LlmRouter {
    /// Speaks as the character.
    pub chat: ModelHandle,
    /// Memory, appraisal and stance work. Same as `chat` when not configured.
    pub background: ModelHandle,
    /// Long-memory embeddings, when configured.
    pub embedding: Option<EmbeddingHandle>,
    /// Describes photos, when configured.
    pub vision: Option<ModelHandle>,
    /// Transcribes voice messages, when configured.
    pub transcription: Option<TranscriptionHandle>,
    clients: BTreeMap<String, Client>,
    /// Debug mode: requests of every route go to this log while it is on.
    debug: Option<DebugLog>,
    /// The debug wrapper of each route with the client it wraps, so a
    /// rebuild that keeps the client keeps the wrapper too.
    wrapped: BTreeMap<&'static str, Wrapped>,
}

/// A client and the debug wrapper around it.
type Wrapped = (Arc<dyn ChatProvider>, Arc<dyn ChatProvider>);

impl std::fmt::Debug for LlmRouter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmRouter")
            .field("chat", &self.chat)
            .field("background", &self.background)
            .field("embedding", &self.embedding)
            .field("vision", &self.vision)
            .field("transcription", &self.transcription)
            .finish()
    }
}

/// Provider name that works without any `[llm.providers]` entry.
const IMPLICIT_PROVIDER: &str = "local";

struct Providers<'a> {
    cfg: &'a LlmConfig,
    env: &'a EnvVars,
    previous: Option<&'a BTreeMap<String, Client>>,
    built: BTreeMap<String, Client>,
}

impl Providers<'_> {
    /// One client per provider name, so routes on the same provider share
    /// its concurrency limit.
    fn get(&mut self, name: &str, used_by: &str) -> Result<Arc<OpenAiCompatible>> {
        if let Some(c) = self.built.get(name) {
            return Ok(c.provider.clone());
        }
        let default_cfg;
        let pcfg = match self.cfg.providers.get(name) {
            Some(p) => p,
            None if self.cfg.providers.is_empty() && name == IMPLICIT_PROVIDER => {
                default_cfg = ProviderConfig::default();
                &default_cfg
            }
            None => {
                return Err(Error::config(format!(
                    "{used_by}.provider `{name}` is not defined in llm.providers"
                )));
            }
        };
        match pcfg.kind {
            ProviderKind::OpenaiCompatible => {}
            ProviderKind::Anthropic => {
                return Err(Error::config(
                    "provider kind `anthropic` is planned but not implemented yet",
                ));
            }
            ProviderKind::Google => {
                return Err(Error::config(
                    "provider kind `google` is planned but not implemented yet",
                ));
            }
        }
        let api_key = pcfg.resolve_api_key_in(self.env);
        // An unchanged provider keeps its client, so requests still running
        // on it share the concurrency limit with new ones.
        let client = match self.previous.and_then(|p| p.get(name)) {
            Some(c) if c.cfg == *pcfg && c.api_key == api_key => c.clone(),
            _ => Client {
                cfg: pcfg.clone(),
                provider: Arc::new(OpenAiCompatible::with_api_key(name, pcfg, api_key.clone())?),
                api_key,
            },
        };
        let p = client.provider.clone();
        self.built.insert(name.to_string(), client);
        Ok(p)
    }
}

fn handle_for(
    providers: &mut Providers<'_>,
    route: &ModelRoute,
    profiles: &ProfileSet,
    used_by: &str,
) -> Result<ModelHandle> {
    if route.model.trim().is_empty() {
        return Err(Error::config(format!("{used_by}.model is empty")));
    }
    let provider = providers.get(&route.provider, used_by)?;
    Ok(ModelHandle {
        provider: provider as Arc<dyn ChatProvider>,
        provider_name: route.provider.clone(),
        model: route.model.trim().to_string(),
        profile: profiles.resolve(route),
    })
}

impl LlmRouter {
    /// Builds handles for the chat, background and embedding routes.
    /// `api_key_env` is looked up in the process environment.
    pub fn from_config(cfg: &LlmConfig, profiles: &ProfileSet) -> Result<Self> {
        Self::build(cfg, profiles, &EnvVars::process(), None)
    }

    /// Same, looking `api_key_env` up in `env` (process environment plus env file).
    pub fn from_config_env(cfg: &LlmConfig, profiles: &ProfileSet, env: &EnvVars) -> Result<Self> {
        Self::build(cfg, profiles, env, None)
    }

    /// A router for a changed config. Providers whose settings did not
    /// change keep their client.
    pub fn rebuild(&self, cfg: &LlmConfig, profiles: &ProfileSet, env: &EnvVars) -> Result<Self> {
        let mut built = Self::build(cfg, profiles, env, Some(&self.clients))?;
        if let Some(log) = &self.debug {
            built.wrapped = self.wrapped.clone();
            built = built.with_debug(log.clone());
        }
        Ok(built)
    }

    /// The same routes with each request written to `log` while debug mode
    /// is on. Kept by [`Self::rebuild`].
    pub fn with_debug(mut self, log: DebugLog) -> Self {
        if self.debug.is_some() {
            return self;
        }
        let mut wrapped = std::mem::take(&mut self.wrapped);
        let mut wrap = |h: &mut ModelHandle, route: &'static str| {
            let inner = h.provider.clone();
            let traced = match wrapped.get(route) {
                Some((was, t)) if Arc::ptr_eq(was, &inner) => t.clone(),
                _ => Arc::new(Traced {
                    inner: inner.clone(),
                    route,
                    log: log.clone(),
                }) as Arc<dyn ChatProvider>,
            };
            wrapped.insert(route, (inner, traced.clone()));
            h.provider = traced;
        };
        wrap(&mut self.chat, "chat");
        wrap(&mut self.background, "background");
        if let Some(v) = self.vision.as_mut() {
            wrap(v, "vision");
        }
        self.wrapped = wrapped;
        if let Some(t) = self.transcription.as_mut() {
            t.provider = Arc::new(TracedStt {
                inner: t.provider.clone(),
                log: log.clone(),
            });
        }
        self.debug = Some(log);
        self
    }

    fn build(
        cfg: &LlmConfig,
        profiles: &ProfileSet,
        env: &EnvVars,
        previous: Option<&BTreeMap<String, Client>>,
    ) -> Result<Self> {
        let mut providers = Providers {
            cfg,
            env,
            previous,
            built: BTreeMap::new(),
        };
        let chat = handle_for(&mut providers, &cfg.chat, profiles, "llm.chat")?;
        let background = match &cfg.background {
            Some(route) => handle_for(&mut providers, route, profiles, "llm.background")?,
            None => chat.clone(),
        };
        let embedding = match &cfg.embedding {
            Some(route) => {
                if route.model.trim().is_empty() {
                    return Err(Error::config("llm.embedding.model is empty"));
                }
                let provider = providers.get(&route.provider, "llm.embedding")?;
                Some(EmbeddingHandle {
                    provider,
                    model: route.model.trim().to_string(),
                    dimensions: route.dimensions.filter(|d| *d > 0),
                })
            }
            None => None,
        };
        let vision = match &cfg.vision {
            Some(route) => Some(handle_for(&mut providers, route, profiles, "llm.vision")?),
            None => None,
        };
        let transcription = match &cfg.transcription {
            Some(route) => {
                if route.model.trim().is_empty() {
                    return Err(Error::config("llm.transcription.model is empty"));
                }
                let provider = providers.get(&route.provider, "llm.transcription")?;
                Some(TranscriptionHandle {
                    provider: provider as Arc<dyn TranscriptionProvider>,
                    provider_name: route.provider.clone(),
                    model: route.model.trim().to_string(),
                    language: route.language.clone().filter(|l| !l.trim().is_empty()),
                })
            }
            None => None,
        };
        Ok(Self {
            chat,
            background,
            embedding,
            vision,
            transcription,
            clients: providers.built,
            debug: None,
            wrapped: BTreeMap::new(),
        })
    }

    /// Diagnostics: lists models on each distinct provider. Embedding-only
    /// providers are probed with a one-word embedding instead.
    pub async fn check(&self) -> Vec<(String, Result<()>)> {
        let mut out: Vec<(String, Result<()>)> = Vec::new();
        for h in [&self.chat, &self.background]
            .into_iter()
            .chain(self.vision.as_ref())
        {
            if out.iter().any(|(n, _)| *n == h.provider_name) {
                continue;
            }
            let res = h.provider.list_models().await.map(|models| {
                tracing::debug!(provider = %h.provider_name, count = models.len(), "provider reachable");
            });
            out.push((h.provider_name.clone(), res));
        }
        if let Some(e) = &self.embedding {
            let name = e.provider.name().to_string();
            if !out.iter().any(|(n, _)| *n == name) {
                let res = e.embed_one("ping").await.map(|_| ());
                out.push((name, res));
            }
        }
        out
    }
}
