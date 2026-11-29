//! Long memory: SQLite rows plus an in-process vector index.
//!
//! Search is brute-force cosine similarity. For one character this stays
//! fast well past 100k memories; the index is rebuilt from SQLite at start.
//! Without an embedding model, recall falls back to keyword matching.

use std::sync::{Arc, RwLock};

use chrono::{DateTime, Utc};
use oshi_core::emotion::EmotionState;
use oshi_core::ids::{ChatId, MemoryId, UserId};
use oshi_core::platform::Platform;
use oshi_core::text::{cosine, jaccard};
use oshi_core::{Error, Result};
use oshi_llm::EmbeddingHandle;
use oshi_store::Db;
use oshi_store::memories::{self, MemoryKind, MemoryQuery, MemoryRecord};
use serde::{Deserialize, Serialize};

use crate::sanitize;

/// A memory before it is stored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryDraft {
    pub kind: MemoryKind,
    pub content: String,
    pub importance: f32,
    pub user_id: Option<UserId>,
    /// When it happened. Defaults to now.
    pub happened_at: Option<DateTime<Utc>>,
    pub tags: Vec<String>,
    pub platform: Option<Platform>,
    pub chat_id: Option<ChatId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Recalled {
    pub memory: MemoryRecord,
    pub score: f32,
}

struct Entry {
    id: MemoryId,
    user: Option<UserId>,
    vec: Vec<f32>,
}

#[derive(Clone)]
pub struct LongMemory {
    db: Db,
    embedder: Option<EmbeddingHandle>,
    index: Arc<RwLock<Vec<Entry>>>,
}

/// Similarity above which a new memory counts as a duplicate.
const DUPLICATE_SIM: f32 = 0.95;

impl LongMemory {
    pub async fn open(db: Db, embedder: Option<EmbeddingHandle>) -> Result<Self> {
        let rows = db.call(|c| memories::all_embeddings(c)).await?;
        let index = rows
            .into_iter()
            .map(|(id, user, vec)| Entry { id, user, vec })
            .collect();
        Ok(Self {
            db,
            embedder,
            index: Arc::new(RwLock::new(index)),
        })
    }

    pub fn has_embedder(&self) -> bool {
        self.embedder.is_some()
    }

    pub fn len(&self) -> usize {
        self.index.read().map(|i| i.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    async fn embed(&self, text: &str) -> Option<Vec<f32>> {
        let e = self.embedder.as_ref()?;
        match e.embed_one(text).await {
            Ok(v) if !v.is_empty() => Some(v),
            Ok(_) => None,
            Err(err) => {
                tracing::warn!(error = %err, "embedding failed, storing memory without vector");
                None
            }
        }
    }

    fn nearest(&self, vec: &[f32], user: Option<UserId>, k: usize) -> Vec<(MemoryId, f32)> {
        let Ok(index) = self.index.read() else {
            return Vec::new();
        };
        let mut scored: Vec<(MemoryId, f32)> = index
            .iter()
            .filter(|e| user.is_none() || e.user.is_none() || e.user == user)
            .map(|e| (e.id, cosine(vec, &e.vec)))
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        scored.truncate(k);
        scored
    }

    /// Stores a memory with the current emotional state. Returns `None`
    /// when it was rejected by the sanitizer or is a duplicate.
    pub async fn remember(
        &self,
        draft: MemoryDraft,
        emotion: &EmotionState,
        now: DateTime<Utc>,
    ) -> Result<Option<MemoryRecord>> {
        let content = match sanitize::sanitize_item(&draft.content) {
            Ok(c) => c,
            Err(why) => {
                tracing::debug!(%why, "memory rejected");
                return Ok(None);
            }
        };
        let vec = self.embed(&content).await;
        if let Some(v) = &vec
            && let Some((dup, sim)) = self.nearest(v, draft.user_id, 1).into_iter().next()
            && sim >= DUPLICATE_SIM
        {
            tracing::debug!(%dup, sim, "duplicate memory skipped");
            return Ok(None);
        }
        if vec.is_none() {
            let existing = self
                .db
                .call({
                    let user = draft.user_id;
                    move |c| {
                        memories::list(
                            c,
                            &MemoryQuery {
                                user_id: user,
                                limit: 200,
                                ..Default::default()
                            },
                        )
                    }
                })
                .await?;
            if existing.iter().any(|m| jaccard(&m.content, &content) > 0.9) {
                return Ok(None);
            }
        }
        let rec = MemoryRecord {
            id: MemoryId::new(),
            user_id: draft.user_id,
            kind: draft.kind,
            content,
            platform: draft.platform,
            chat_id: draft.chat_id,
            created_at: draft.happened_at.unwrap_or(now),
            emotion: emotion.clone(),
            importance: draft.importance.clamp(0.0, 1.0),
            tags: draft.tags,
            embedding: vec.clone(),
            embedding_model: vec
                .as_ref()
                .and(self.embedder.as_ref())
                .map(|e| e.model.clone()),
            recall_count: 0,
            last_recalled_at: None,
        };
        let stored = rec.clone();
        self.db.call(move |c| memories::insert(c, &stored)).await?;
        if let Some(v) = vec
            && let Ok(mut idx) = self.index.write()
        {
            idx.push(Entry {
                id: rec.id,
                user: rec.user_id,
                vec: v,
            });
        }
        Ok(Some(rec))
    }

    /// Finds memories related to `query`. Scores blend similarity with
    /// importance so that big moments surface more easily.
    pub async fn recall(
        &self,
        query: &str,
        user: Option<UserId>,
        k: usize,
        min_score: f32,
        now: DateTime<Utc>,
    ) -> Result<Vec<Recalled>> {
        let k = k.max(1);
        let mut out: Vec<Recalled> = Vec::new();
        if let Some(qv) = self.embed(query).await {
            let hits = self.nearest(&qv, user, k * 3);
            let ids: Vec<MemoryId> = hits.iter().map(|h| h.0).collect();
            let rows = self
                .db
                .call(move |c| {
                    let mut v = Vec::new();
                    for id in ids {
                        if let Some(m) = memories::get(c, &id)? {
                            v.push(m);
                        }
                    }
                    Ok(v)
                })
                .await?;
            for m in rows {
                let sim = hits
                    .iter()
                    .find(|h| h.0 == m.id)
                    .map(|h| h.1)
                    .unwrap_or(0.0);
                if sim < min_score {
                    continue;
                }
                let score = sim * (0.85 + 0.15 * m.importance);
                out.push(Recalled { memory: m, score });
            }
        } else {
            let rows = self
                .db
                .call(move |c| {
                    memories::list(
                        c,
                        &MemoryQuery {
                            user_id: user,
                            include_global: true,
                            limit: 500,
                            ..Default::default()
                        },
                    )
                })
                .await?;
            for m in rows {
                let sim = jaccard(query, &m.content);
                if sim < min_score * 0.5 {
                    continue;
                }
                let score = sim * (0.85 + 0.15 * m.importance);
                out.push(Recalled { memory: m, score });
            }
        }
        out.sort_by(|a, b| b.score.total_cmp(&a.score));
        out.truncate(k);
        let ids: Vec<MemoryId> = out.iter().map(|r| r.memory.id).collect();
        if !ids.is_empty() {
            self.db
                .call(move |c| memories::mark_recalled(c, &ids, now))
                .await?;
        }
        Ok(out)
    }

    pub async fn forget(&self, id: MemoryId) -> Result<bool> {
        let removed = self.db.call(move |c| memories::delete(c, &id)).await?;
        if removed && let Ok(mut idx) = self.index.write() {
            idx.retain(|e| e.id != id);
        }
        Ok(removed)
    }

    pub async fn list(&self, q: MemoryQuery) -> Result<Vec<MemoryRecord>> {
        self.db.call(move |c| memories::list(c, &q)).await
    }

    /// Embeds memories that were stored without a vector. Returns how many were fixed.
    pub async fn backfill(&self, limit: usize) -> Result<usize> {
        let Some(e) = self.embedder.clone() else {
            return Ok(0);
        };
        let rows = self
            .db
            .call(move |c| memories::missing_embeddings(c, limit))
            .await?;
        if rows.is_empty() {
            return Ok(0);
        }
        let texts: Vec<String> = rows.iter().map(|r| r.content.clone()).collect();
        let vecs = e.embed(texts).await?;
        if vecs.len() != rows.len() {
            return Err(Error::backend("embedding count mismatch"));
        }
        let model = e.model.clone();
        let pairs: Vec<(MemoryId, Option<UserId>, Vec<f32>)> = rows
            .iter()
            .zip(vecs)
            .map(|(r, v)| (r.id, r.user_id, v))
            .collect();
        let n = pairs.len();
        let to_store = pairs
            .iter()
            .map(|(id, _, v)| (*id, v.clone()))
            .collect::<Vec<_>>();
        self.db
            .call(move |c| {
                for (id, v) in &to_store {
                    memories::set_embedding(c, id, v, &model)?;
                }
                Ok(())
            })
            .await?;
        if let Ok(mut idx) = self.index.write() {
            for (id, user, vec) in pairs {
                idx.push(Entry { id, user, vec });
            }
        }
        Ok(n)
    }
}

/// Prompt block for recalled memories, oldest first, with date, time and
/// how she felt.
pub fn render_recalled(items: &[Recalled], tz: chrono_tz::Tz) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut sorted: Vec<&Recalled> = items.iter().collect();
    sorted.sort_by_key(|r| r.memory.created_at);
    let mut out = String::from("Things you remember that may be related:\n");
    for r in sorted {
        let local = r.memory.created_at.with_timezone(&tz);
        let feeling = r
            .memory
            .emotion
            .dominant()
            .map(|(e, _)| format!(", you felt {}", e.as_str()))
            .unwrap_or_default();
        out.push_str(&format!(
            "- {}{}: {}\n",
            local.format("%-d %B %Y, %H:%M"),
            feeling,
            r.memory.content
        ));
    }
    out.trim_end().to_string()
}
