//! Long memory: SQLite rows plus an in-process vector index.
//!
//! Search is brute-force cosine similarity. For one character this stays
//! fast well past 100k memories; the index is rebuilt from SQLite at start.
//! Without an embedding model, recall falls back to keyword matching.
//!
//! Each row records the vector space it was embedded in (model, plus the
//! size when vectors are cut). The index only holds vectors of the current
//! space. When the embedding model changes, rows from the old space drop
//! out of vector search until [`LongMemory::backfill`] re-embeds them.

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

/// Vectors of one space.
#[derive(Default)]
struct Index {
    space: Option<String>,
    entries: Vec<Entry>,
}

#[derive(Clone)]
pub struct LongMemory {
    db: Db,
    embedder: Arc<RwLock<Option<EmbeddingHandle>>>,
    index: Arc<RwLock<Index>>,
}

/// Similarity above which a new memory counts as a duplicate.
const DUPLICATE_SIM: f32 = 0.95;
/// How far above the median candidate a memory must be to be recalled
/// under `min_score`.
const STANDOUT_MARGIN: f32 = 0.12;

async fn load_space(db: &Db, space: Option<String>) -> Result<Vec<Entry>> {
    let Some(space) = space else {
        return Ok(Vec::new());
    };
    let rows = db
        .call(move |c| memories::embeddings_in_space(c, &space))
        .await?;
    Ok(rows
        .into_iter()
        .map(|(id, user, vec)| Entry { id, user, vec })
        .collect())
}

impl LongMemory {
    pub async fn open(db: Db, embedder: Option<EmbeddingHandle>) -> Result<Self> {
        let space = embedder.as_ref().map(|e| e.space());
        let entries = load_space(&db, space.clone()).await?;
        Ok(Self {
            db,
            embedder: Arc::new(RwLock::new(embedder)),
            index: Arc::new(RwLock::new(Index { space, entries })),
        })
    }

    fn embedder(&self) -> Option<EmbeddingHandle> {
        self.embedder.read().ok().and_then(|e| e.clone())
    }

    pub fn has_embedder(&self) -> bool {
        self.embedder.read().is_ok_and(|e| e.is_some())
    }

    /// Vector space of the current embedder, e.g. `nomic-embed-text`.
    pub fn embedding_space(&self) -> Option<String> {
        self.embedder().map(|e| e.space())
    }

    /// Switches the embedding model. When the vector space changes, the
    /// index is rebuilt from the rows already in the new space and the rest
    /// wait for [`Self::backfill`]. Returns whether the space changed.
    pub async fn set_embedder(&self, embedder: Option<EmbeddingHandle>) -> Result<bool> {
        let space = embedder.as_ref().map(|e| e.space());
        if let Ok(mut e) = self.embedder.write() {
            *e = embedder;
        }
        {
            let Ok(mut idx) = self.index.write() else {
                return Ok(false);
            };
            if idx.space == space {
                return Ok(false);
            }
            // Switch first, so memories stored during the reload land here.
            idx.space = space.clone();
            idx.entries.clear();
        }
        let loaded = load_space(&self.db, space.clone()).await?;
        if let Ok(mut idx) = self.index.write()
            && idx.space == space
        {
            let added = std::mem::replace(&mut idx.entries, loaded);
            for e in added {
                if !idx.entries.iter().any(|x| x.id == e.id) {
                    idx.entries.push(e);
                }
            }
        }
        Ok(true)
    }

    pub fn len(&self) -> usize {
        self.index.read().map(|i| i.entries.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The vector and its space.
    async fn embed(&self, text: &str) -> Option<(Vec<f32>, String)> {
        let e = self.embedder()?;
        match e.embed_one(text).await {
            Ok(v) if !v.is_empty() => Some((v, e.space())),
            Ok(_) => None,
            Err(err) => {
                tracing::warn!(error = %err, "embedding failed, storing memory without vector");
                None
            }
        }
    }

    /// The `k` closest memories, plus the median similarity of every
    /// candidate when there are at least three of them.
    fn nearest(
        &self,
        vec: &[f32],
        space: &str,
        user: Option<UserId>,
        k: usize,
    ) -> (Vec<(MemoryId, f32)>, Option<f32>) {
        let Ok(index) = self.index.read() else {
            return (Vec::new(), None);
        };
        if index.space.as_deref() != Some(space) {
            return (Vec::new(), None);
        }
        let mut scored: Vec<(MemoryId, f32)> = index
            .entries
            .iter()
            .filter(|e| user.is_none() || e.user.is_none() || e.user == user)
            .map(|e| (e.id, cosine(vec, &e.vec)))
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        let median = (scored.len() >= 3).then(|| scored[scored.len() / 2].1);
        scored.truncate(k);
        (scored, median)
    }

    fn push(&self, space: &str, entry: Entry) {
        if let Ok(mut idx) = self.index.write()
            && idx.space.as_deref() == Some(space)
        {
            idx.entries.push(entry);
        }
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
        let embedded = self.embed(&content).await;
        if let Some((v, space)) = &embedded
            && let Some((dup, sim)) = self
                .nearest(v, space, draft.user_id, 1)
                .0
                .into_iter()
                .next()
            && sim >= DUPLICATE_SIM
        {
            tracing::debug!(%dup, sim, "duplicate memory skipped");
            return Ok(None);
        }
        if embedded.is_none() {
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
            embedding: embedded.as_ref().map(|(v, _)| v.clone()),
            embedding_model: embedded.as_ref().map(|(_, s)| s.clone()),
            recall_count: 0,
            last_recalled_at: None,
        };
        let stored = rec.clone();
        self.db.call(move |c| memories::insert(c, &stored)).await?;
        if let Some((v, space)) = embedded {
            self.push(
                &space,
                Entry {
                    id: rec.id,
                    user: rec.user_id,
                    vec: v,
                },
            );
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
        if let Some((qv, space)) = self.embed(query).await {
            let (hits, median) = self.nearest(&qv, &space, user, k * 3);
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
                // Embedders differ in range: a memory far closer than the
                // typical one counts even under the absolute threshold.
                let stands_out = median.is_some_and(|m| sim - m >= STANDOUT_MARGIN);
                if sim < min_score && !stands_out {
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
            idx.entries.retain(|e| e.id != id);
        }
        Ok(removed)
    }

    /// Takes memories deleted elsewhere (with their chat or person) out of
    /// the vector index.
    pub fn unindex(&self, ids: &[MemoryId]) {
        if ids.is_empty() {
            return;
        }
        let gone: std::collections::HashSet<&MemoryId> = ids.iter().collect();
        if let Ok(mut idx) = self.index.write() {
            idx.entries.retain(|e| !gone.contains(&e.id));
        }
    }

    pub async fn list(&self, q: MemoryQuery) -> Result<Vec<MemoryRecord>> {
        self.db.call(move |c| memories::list(c, &q)).await
    }

    /// Embeds memories stored without a vector or in another vector space.
    /// Returns how many were embedded.
    pub async fn backfill(&self, limit: usize) -> Result<usize> {
        let Some(e) = self.embedder() else {
            return Ok(0);
        };
        let space = e.space();
        let rows = self
            .db
            .call({
                let space = space.clone();
                move |c| memories::needing_embedding(c, &space, limit)
            })
            .await?;
        if rows.is_empty() {
            return Ok(0);
        }
        let texts: Vec<String> = rows.iter().map(|r| r.content.clone()).collect();
        let vecs = e.embed(texts).await?;
        if vecs.len() != rows.len() {
            return Err(Error::backend("embedding count mismatch"));
        }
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
            .call({
                let space = space.clone();
                move |c| {
                    for (id, v) in &to_store {
                        memories::set_embedding(c, id, v, &space)?;
                    }
                    Ok(())
                }
            })
            .await?;
        if let Ok(mut idx) = self.index.write()
            && idx.space.as_deref() == Some(space.as_str())
        {
            let fresh: std::collections::HashSet<MemoryId> = pairs.iter().map(|p| p.0).collect();
            idx.entries.retain(|x| !fresh.contains(&x.id));
            for (id, user, vec) in pairs {
                idx.entries.push(Entry { id, user, vec });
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
