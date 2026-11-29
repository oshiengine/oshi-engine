use chrono::{DateTime, Duration, Utc};
use oshi_core::ids::{StanceId, UserId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementKind {
    Question,
    Affirmation,
}

/// An earlier rating of a stance, kept when she changes her mind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Revision {
    pub score: u8,
    #[serde(default)]
    pub reason: String,
    pub rated_at: DateTime<Utc>,
    pub locked_until: DateTime<Utc>,
    #[serde(default)]
    pub emotion: String,
    /// Wording of the statement when this rating was given.
    #[serde(default)]
    pub statement: String,
}

/// Her position on one statement, 0 (fully disagree, no) to 10 (fully
/// agree, yes).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stance {
    pub id: StanceId,
    /// `None` for positions that hold for everyone.
    #[serde(default)]
    pub user_id: Option<UserId>,
    pub statement: String,
    pub kind: StatementKind,
    pub score: u8,
    #[serde(default)]
    pub reason: String,
    /// Her mood when she rated it, from `EmotionState::describe`.
    #[serde(default)]
    pub emotion: String,
    pub rated_at: DateTime<Utc>,
    pub locked_until: DateTime<Utc>,
    /// Times the user pushed back while the stance was locked.
    #[serde(default)]
    pub challenges: u32,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub revisions: Vec<Revision>,
    /// Stored as base64 of little-endian `f32` bytes.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "embedding_b64"
    )]
    pub embedding: Option<Vec<f32>>,
}

impl Stance {
    pub fn is_locked(&self, now: DateTime<Utc>) -> bool {
        now < self.locked_until
    }

    /// Time left on the lock, `None` once it expired.
    pub fn remaining(&self, now: DateTime<Utc>) -> Option<Duration> {
        self.is_locked(now).then(|| self.locked_until - now)
    }

    /// 0-1 "strongly disagree", 2-3 "disagree", 4-6 "mixed", 7-8 "agree",
    /// 9-10 "strongly agree".
    pub fn agreement_label(&self) -> &'static str {
        agreement_label(self.score)
    }
}

pub(crate) fn agreement_label(score: u8) -> &'static str {
    match score {
        0..=1 => "strongly disagree",
        2..=3 => "disagree",
        4..=6 => "mixed",
        7..=8 => "agree",
        _ => "strongly agree",
    }
}

#[derive(Debug, Clone)]
pub struct RateRequest {
    pub user_id: Option<UserId>,
    pub statement: String,
    pub kind: StatementKind,
    /// Clamped to `0..=10`.
    pub score: u8,
    pub reason: String,
    pub platform: Option<String>,
    pub embedding: Option<Vec<f32>>,
}

#[derive(Debug, Clone)]
pub enum RateOutcome {
    /// First rating of this statement.
    Created(Stance),
    /// The lock had expired and she rated it again.
    Revised { previous: u8, stance: Stance },
    /// Still locked: the stored rating stands.
    Locked { stance: Stance, remaining: Duration },
}

impl RateOutcome {
    pub fn stance(&self) -> &Stance {
        match self {
            RateOutcome::Created(s) => s,
            RateOutcome::Revised { stance, .. } | RateOutcome::Locked { stance, .. } => stance,
        }
    }
}

/// One item from the stance extraction pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractedStatement {
    pub statement: String,
    pub kind: StatementKind,
    pub score: u8,
    pub reason: String,
}

mod embedding_b64 {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<Vec<f32>>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(v) => s.serialize_str(&encode(v)),
            None => s.serialize_none(),
        }
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Repr {
        B64(String),
        List(Vec<f32>),
    }

    /// Bad data drops the embedding instead of failing the whole ledger;
    /// matching then falls back to word overlap.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<f32>>, D::Error> {
        let repr = Option::<serde_json::Value>::deserialize(d)?;
        let Some(value) = repr else {
            return Ok(None);
        };
        Ok(match serde_json::from_value::<Repr>(value) {
            Ok(Repr::B64(s)) => decode(&s),
            Ok(Repr::List(v)) => Some(v),
            Err(_) => None,
        }
        .filter(|v| !v.is_empty() && v.iter().all(|x| x.is_finite())))
    }

    pub fn encode(v: &[f32]) -> String {
        let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        STANDARD.encode(bytes)
    }

    pub fn decode(s: &str) -> Option<Vec<f32>> {
        let bytes = STANDARD.decode(s.trim()).ok()?;
        if bytes.len() % 4 != 0 {
            return None;
        }
        let (chunks, _) = bytes.as_chunks::<4>();
        Some(chunks.iter().map(|c| f32::from_le_bytes(*c)).collect())
    }
}
