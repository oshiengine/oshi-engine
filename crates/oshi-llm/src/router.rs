//! Builds model handles from `[llm]` config.

use std::collections::BTreeMap;
use std::sync::Arc;

use oshi_core::config::{LlmConfig, ModelRoute, ProviderConfig, ProviderKind};
use oshi_core::{Error, Result};

use crate::handle::{EmbeddingHandle, ModelHandle};
use crate::openai::OpenAiCompatible;
use crate::profile::ProfileSet;
use crate::provider::ChatProvider;

/// The models the engine talks to.
#[derive(Clone)]
pub struct LlmRouter {
    /// Speaks as the character.
    pub chat: ModelHandle,
    /// Memory, appraisal and stance work. Same as `chat` when not configured.
    pub background: ModelHandle,
    /// Long-memory embeddings, when configured.
    pub embedding: Option<EmbeddingHandle>,
}

impl std::fmt::Debug for LlmRouter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmRouter")
            .field("chat", &self.chat)
            .field("background", &self.background)
            .field("embedding", &self.embedding)
            .finish()
    }
}

/// Provider name that works without any `[llm.providers]` entry.
const IMPLICIT_PROVIDER: &str = "local";

struct Providers<'a> {
    cfg: &'a LlmConfig,
    built: BTreeMap<String, Arc<OpenAiCompatible>>,
}

impl Providers<'_> {
    /// One client per provider name, so routes on the same provider share
    /// its concurrency limit.
    fn get(&mut self, name: &str, used_by: &str) -> Result<Arc<OpenAiCompatible>> {
        if let Some(p) = self.built.get(name) {
            return Ok(p.clone());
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
        let p = Arc::new(OpenAiCompatible::new(name, pcfg)?);
        self.built.insert(name.to_string(), p.clone());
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
    pub fn from_config(cfg: &LlmConfig, profiles: &ProfileSet) -> Result<Self> {
        let mut providers = Providers {
            cfg,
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
        Ok(Self {
            chat,
            background,
            embedding,
        })
    }

    /// Diagnostics: lists models on each distinct provider. Embedding-only
    /// providers are probed with a one-word embedding instead.
    pub async fn check(&self) -> Vec<(String, Result<()>)> {
        let mut out: Vec<(String, Result<()>)> = Vec::new();
        for h in [&self.chat, &self.background] {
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
