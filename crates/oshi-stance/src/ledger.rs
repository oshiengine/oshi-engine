use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use oshi_core::config::StanceConfig;
use oshi_core::emotion::EmotionState;
use oshi_core::ids::{StanceId, UserId};
use oshi_core::text::{cosine, jaccard};
use oshi_core::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::prompt::normalize_statement;
use crate::stance::{RateOutcome, RateRequest, Revision, Stance};

const FILE_VERSION: u32 = 1;
/// Word overlap is a weaker signal than embeddings, so its threshold is
/// `match_threshold * 0.75`.
const LEXICAL_FACTOR: f32 = 0.75;
/// Share of the match threshold that counts as "related" for the prompt.
const RELATED_FACTOR: f32 = 0.6;

#[derive(Serialize)]
struct FileRef<'a> {
    version: u32,
    entries: &'a [Stance],
}

#[derive(Deserialize)]
struct FileOwned {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: Vec<Value>,
}

/// Lock length in minutes:
/// `base_lock_minutes × (0.5 + 3.5·e²) × (0.6 + 0.8·stubbornness) × emotion_modifier`,
/// with `e = |score − 5| / 5`, clamped to `min_lock_minutes..=max_lock_hours·60`.
///
/// With the defaults (240 min base) a calm, averagely stubborn 5/10 locks
/// for 2 hours and a 0/10 or 10/10 for 16 hours.
pub fn lock_duration(
    cfg: &StanceConfig,
    score: u8,
    stubbornness: f32,
    emotion_modifier: f32,
) -> Duration {
    let e = (score.min(10) as f32 - 5.0).abs() / 5.0;
    let stub = if stubbornness.is_finite() {
        stubbornness.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let emo = if emotion_modifier.is_finite() {
        emotion_modifier.max(0.0)
    } else {
        1.0
    };
    let base = finite_or(cfg.base_lock_minutes, 240.0).max(0.0);
    let min = finite_or(cfg.min_lock_minutes, 20.0).max(0.0);
    let max = (finite_or(cfg.max_lock_hours, 336.0) * 60.0).max(min);
    let minutes = (base * (0.5 + 3.5 * e * e) * (0.6 + 0.8 * stub) * emo)
        .max(min)
        .min(max)
        // Ten years is plenty and keeps the conversion in range.
        .min(5_256_000.0);
    Duration::milliseconds((minutes as f64 * 60_000.0).round() as i64)
}

fn finite_or(v: f32, d: f32) -> f32 {
    if v.is_finite() { v } else { d }
}

/// Her rated positions, persisted as a JSON file.
#[derive(Debug, Clone)]
pub struct StanceLedger {
    path: PathBuf,
    cfg: StanceConfig,
    entries: Vec<Stance>,
}

impl StanceLedger {
    /// Loads the ledger at `path`. A missing file gives an empty ledger. A
    /// file that is not valid JSON is renamed to `<file>.corrupt-<unix ts>`
    /// and the ledger starts empty. Entries that fail to parse are skipped,
    /// after a copy of the file is kept the same way.
    pub fn open(path: &Path, cfg: StanceConfig) -> Result<Self> {
        let mut ledger = Self {
            path: path.to_path_buf(),
            cfg,
            entries: Vec::new(),
        };
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ledger),
            Err(e) => return Err(Error::from(e).context(path.display())),
        };
        if raw.trim().is_empty() {
            return Ok(ledger);
        }
        let values = match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Array(items)) => Some(items),
            Ok(v @ Value::Object(_)) => serde_json::from_value::<FileOwned>(v).ok().map(|f| {
                if f.version > FILE_VERSION {
                    tracing::warn!(path = %path.display(), version = f.version, "stance ledger is newer than this engine");
                }
                f.entries
            }),
            _ => None,
        };
        let Some(values) = values else {
            let moved = set_aside(path, true)?;
            tracing::warn!(path = %path.display(), moved_to = %moved.display(), "stance ledger was corrupt, starting empty");
            return Ok(ledger);
        };
        let total = values.len();
        ledger.entries = values
            .into_iter()
            .filter_map(|v| serde_json::from_value::<Stance>(v).ok())
            .collect();
        if ledger.entries.len() < total {
            let copy = set_aside(path, false)?;
            tracing::warn!(
                path = %path.display(),
                skipped = total - ledger.entries.len(),
                copy = %copy.display(),
                "skipped unreadable stance entries"
            );
        }
        for s in &mut ledger.entries {
            s.score = s.score.min(10);
        }
        Ok(ledger)
    }

    /// Writes the ledger atomically as pretty JSON `{"version":1,"entries":[...]}`.
    pub fn save(&self) -> Result<()> {
        let body = serde_json::to_vec_pretty(&FileRef {
            version: FILE_VERSION,
            entries: &self.entries,
        })?;
        oshi_core::paths::write_atomic(&self.path, &body)
            .map_err(|e| Error::from(e).context(self.path.display()))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn config(&self) -> &StanceConfig {
        &self.cfg
    }

    /// Replaces the config. Existing entries and their lock timers stay;
    /// new ratings use the new lock times.
    pub fn set_config(&mut self, cfg: StanceConfig) {
        self.cfg = cfg;
    }

    pub fn entries(&self) -> &[Stance] {
        &self.entries
    }

    pub fn get(&self, id: StanceId) -> Option<&Stance> {
        self.entries.iter().find(|s| s.id == id)
    }

    pub fn remove(&mut self, id: StanceId) -> bool {
        let before = self.entries.len();
        self.entries.retain(|s| s.id != id);
        self.entries.len() != before
    }

    fn threshold(&self) -> f32 {
        let t = finite_or(self.cfg.match_threshold, 0.8);
        t.clamp(0.05, 1.0)
    }

    /// Similarity of `statement` to entry `s` and the threshold that applies:
    /// cosine when both have embeddings of the same size, otherwise Jaccard
    /// on normalized words with a lower threshold.
    fn similarity(&self, s: &Stance, statement: &str, embedding: Option<&[f32]>) -> (f32, f32) {
        let t = self.threshold();
        match (embedding, s.embedding.as_deref()) {
            (Some(a), Some(b)) if !a.is_empty() && a.len() == b.len() => (cosine(a, b), t),
            _ => (
                jaccard(
                    &normalize_statement(statement),
                    &normalize_statement(&s.statement),
                ),
                t * LEXICAL_FACTOR,
            ),
        }
    }

    fn visible_to(s: &Stance, user: Option<UserId>) -> bool {
        s.user_id.is_none() || s.user_id == user
    }

    /// Best entry for `statement` from this user or global, as (index,
    /// similarity). Candidates must reach their method's threshold; the best
    /// is the one furthest above it, newest first on ties.
    pub fn find_match(
        &self,
        user: Option<UserId>,
        statement: &str,
        embedding: Option<&[f32]>,
    ) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32, f32)> = None;
        for (i, s) in self.entries.iter().enumerate() {
            if !Self::visible_to(s, user) {
                continue;
            }
            let (sim, thr) = self.similarity(s, statement, embedding);
            if !sim.is_finite() || sim < thr {
                continue;
            }
            let rank = sim / thr;
            let better = match best {
                None => true,
                Some((j, _, r)) => rank > r || (rank == r && s.rated_at > self.entries[j].rated_at),
            };
            if better {
                best = Some((i, sim, rank));
            }
        }
        best.map(|(i, sim, _)| (i, sim))
    }

    /// Records her rating of a statement. Does not save.
    ///
    /// A matching locked entry stays as it is and counts a challenge
    /// (`Locked`). A matching unlocked entry keeps its old rating in
    /// `revisions` and takes the new one with a new lock (`Revised`).
    /// Otherwise a new entry is added (`Created`). `stubbornness` comes from
    /// the character profile and `emotion_modifier` from
    /// `oshi_emotion::stubbornness_modifier`.
    pub fn rate(
        &mut self,
        req: RateRequest,
        emotion: &EmotionState,
        stubbornness: f32,
        emotion_modifier: f32,
        now: DateTime<Utc>,
    ) -> RateOutcome {
        let score = req.score.min(10);
        let lock = lock_duration(&self.cfg, score, stubbornness, emotion_modifier);
        let mood = emotion.describe();
        let statement = req.statement.trim().to_string();
        let embedding = req
            .embedding
            .filter(|v| !v.is_empty() && v.iter().all(|x| x.is_finite()));

        if let Some((i, _)) = self.find_match(req.user_id, &statement, embedding.as_deref()) {
            let s = &mut self.entries[i];
            if let Some(remaining) = s.remaining(now) {
                s.challenges = s.challenges.saturating_add(1);
                return RateOutcome::Locked {
                    stance: s.clone(),
                    remaining,
                };
            }
            let previous = s.score;
            s.revisions.push(Revision {
                score: s.score,
                reason: std::mem::take(&mut s.reason),
                rated_at: s.rated_at,
                locked_until: s.locked_until,
                emotion: std::mem::take(&mut s.emotion),
                statement: s.statement.clone(),
            });
            if !statement.is_empty() {
                s.statement = statement;
            }
            s.kind = req.kind;
            s.score = score;
            s.reason = req.reason.trim().to_string();
            s.emotion = mood;
            s.rated_at = now;
            s.locked_until = now + lock;
            s.challenges = 0;
            if req.platform.is_some() {
                s.platform = req.platform;
            }
            if embedding.is_some() {
                s.embedding = embedding;
            }
            return RateOutcome::Revised {
                previous,
                stance: s.clone(),
            };
        }

        let stance = Stance {
            id: StanceId::new(),
            user_id: req.user_id,
            statement,
            kind: req.kind,
            score,
            reason: req.reason.trim().to_string(),
            emotion: mood,
            rated_at: now,
            locked_until: now + lock,
            challenges: 0,
            platform: req.platform,
            revisions: Vec::new(),
            embedding,
        };
        self.entries.push(stance.clone());
        RateOutcome::Created(stance)
    }

    /// Counts one push from the user against this stance.
    pub fn challenge(&mut self, id: StanceId) -> Option<&Stance> {
        let s = self.entries.iter_mut().find(|s| s.id == id)?;
        s.challenges = s.challenges.saturating_add(1);
        Some(s)
    }

    /// Entries related to `text` (similarity at least 0.6 × the threshold of
    /// the method used), best first, at most `limit`.
    pub fn relevant(
        &self,
        user: Option<UserId>,
        text: &str,
        embedding: Option<&[f32]>,
        limit: usize,
    ) -> Vec<(&Stance, f32)> {
        let mut out: Vec<(&Stance, f32, f32)> = self
            .entries
            .iter()
            .filter(|s| Self::visible_to(s, user))
            .filter_map(|s| {
                let (sim, thr) = self.similarity(s, text, embedding);
                (sim.is_finite() && sim >= thr * RELATED_FACTOR).then_some((s, sim, sim / thr))
            })
            .collect();
        out.sort_by(|a, b| b.2.total_cmp(&a.2).then(b.0.rated_at.cmp(&a.0.rated_at)));
        out.truncate(limit);
        out.into_iter().map(|(s, sim, _)| (s, sim)).collect()
    }

    /// Locked entries for this user (and global ones), most recently rated first.
    pub fn active(&self, user: Option<UserId>, now: DateTime<Utc>, limit: usize) -> Vec<&Stance> {
        let mut out: Vec<&Stance> = self
            .entries
            .iter()
            .filter(|s| Self::visible_to(s, user) && s.is_locked(now))
            .collect();
        out.sort_by_key(|s| std::cmp::Reverse(s.rated_at));
        out.truncate(limit);
        out
    }
}

/// Renames (or copies) a bad ledger file to `<file>.corrupt-<unix ts>`.
fn set_aside(path: &Path, rename: bool) -> Result<PathBuf> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "stances.json".into());
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut target = dir.join(format!("{name}.corrupt-{ts}"));
    let mut n = 1;
    while target.exists() {
        target = dir.join(format!("{name}.corrupt-{ts}-{n}"));
        n += 1;
    }
    if rename {
        std::fs::rename(path, &target)?;
    } else {
        std::fs::copy(path, &target)?;
    }
    Ok(target)
}
