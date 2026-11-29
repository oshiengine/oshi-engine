//! Emotion and relationship data model. The dynamics (decay, appraisal,
//! mood) live in `oshi-emotion`; this module only defines the shape that is
//! stored with memories, sent in events and shown in the UI.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::UserId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Emotion {
    Joy,
    Sadness,
    Anger,
    Fear,
    Surprise,
    Disgust,
    Affection,
    Trust,
    Loneliness,
    Stress,
    Boredom,
    Excitement,
}

impl Emotion {
    pub const ALL: [Emotion; 12] = [
        Emotion::Joy,
        Emotion::Sadness,
        Emotion::Anger,
        Emotion::Fear,
        Emotion::Surprise,
        Emotion::Disgust,
        Emotion::Affection,
        Emotion::Trust,
        Emotion::Loneliness,
        Emotion::Stress,
        Emotion::Boredom,
        Emotion::Excitement,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Emotion::Joy => "joy",
            Emotion::Sadness => "sadness",
            Emotion::Anger => "anger",
            Emotion::Fear => "fear",
            Emotion::Surprise => "surprise",
            Emotion::Disgust => "disgust",
            Emotion::Affection => "affection",
            Emotion::Trust => "trust",
            Emotion::Loneliness => "loneliness",
            Emotion::Stress => "stress",
            Emotion::Boredom => "boredom",
            Emotion::Excitement => "excitement",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|e| e.as_str().eq_ignore_ascii_case(s.trim()))
    }

    /// Pleasure, arousal and dominance weights used to derive the PAD vector.
    pub fn pad(self) -> (f32, f32, f32) {
        match self {
            Emotion::Joy => (0.8, 0.4, 0.3),
            Emotion::Sadness => (-0.7, -0.4, -0.4),
            Emotion::Anger => (-0.6, 0.7, 0.5),
            Emotion::Fear => (-0.7, 0.6, -0.6),
            Emotion::Surprise => (0.1, 0.8, -0.1),
            Emotion::Disgust => (-0.6, 0.3, 0.3),
            Emotion::Affection => (0.8, 0.2, 0.1),
            Emotion::Trust => (0.5, -0.1, 0.2),
            Emotion::Loneliness => (-0.5, -0.3, -0.4),
            Emotion::Stress => (-0.5, 0.6, -0.3),
            Emotion::Boredom => (-0.3, -0.6, -0.1),
            Emotion::Excitement => (0.6, 0.9, 0.3),
        }
    }
}

/// Intensity of each emotion in `0.0..=1.0`, plus physical energy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmotionState {
    pub levels: BTreeMap<Emotion, f32>,
    /// Physical energy, `0.0` exhausted, `1.0` fully rested.
    pub energy: f32,
    pub updated_at: DateTime<Utc>,
}

impl Default for EmotionState {
    fn default() -> Self {
        Self::neutral(Utc::now())
    }
}

impl EmotionState {
    pub fn neutral(at: DateTime<Utc>) -> Self {
        let mut levels = BTreeMap::new();
        levels.insert(Emotion::Joy, 0.3);
        levels.insert(Emotion::Trust, 0.3);
        Self {
            levels,
            energy: 0.7,
            updated_at: at,
        }
    }

    pub fn get(&self, e: Emotion) -> f32 {
        self.levels.get(&e).copied().unwrap_or(0.0)
    }

    pub fn set(&mut self, e: Emotion, v: f32) {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.001 {
            self.levels.remove(&e);
        } else {
            self.levels.insert(e, v);
        }
    }

    /// Pleasure / arousal / dominance in `-1.0..=1.0`.
    pub fn pad(&self) -> (f32, f32, f32) {
        let (mut p, mut a, mut d, mut w) = (0.0, 0.0, 0.0, 0.0);
        for (e, v) in &self.levels {
            let (ep, ea, ed) = e.pad();
            p += ep * v;
            a += ea * v;
            d += ed * v;
            w += v;
        }
        if w <= f32::EPSILON {
            return (0.0, (self.energy - 0.5) * 0.4, 0.0);
        }
        let n = w.max(1.0);
        (
            (p / n).clamp(-1.0, 1.0),
            ((a / n) + (self.energy - 0.5) * 0.3).clamp(-1.0, 1.0),
            (d / n).clamp(-1.0, 1.0),
        )
    }

    pub fn valence(&self) -> f32 {
        self.pad().0
    }

    pub fn arousal(&self) -> f32 {
        self.pad().1
    }

    /// Strongest emotion, if any is above a noticeable level.
    pub fn dominant(&self) -> Option<(Emotion, f32)> {
        self.levels
            .iter()
            .filter(|(_, v)| **v >= 0.15)
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(e, v)| (*e, *v))
    }

    /// Short description such as "mostly joy, a bit of stress, tired".
    pub fn describe(&self) -> String {
        let mut items: Vec<(Emotion, f32)> = self
            .levels
            .iter()
            .filter(|(_, v)| **v >= 0.15)
            .map(|(e, v)| (*e, *v))
            .collect();
        items.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut parts: Vec<String> = items
            .iter()
            .take(3)
            .map(|(e, v)| {
                let q = if *v >= 0.7 {
                    "strong"
                } else if *v >= 0.4 {
                    "clear"
                } else {
                    "slight"
                };
                format!("{q} {}", e.as_str())
            })
            .collect();
        if parts.is_empty() {
            parts.push("calm".into());
        }
        let energy = if self.energy < 0.25 {
            "exhausted"
        } else if self.energy < 0.45 {
            "tired"
        } else if self.energy > 0.8 {
            "energetic"
        } else {
            "rested"
        };
        format!("{}; {energy}", parts.join(", "))
    }
}

/// How the character feels about one user. Drives reply priority and
/// spontaneous messages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Relationship {
    pub user_id: UserId,
    /// `0.0..=1.0`, how much she likes this person.
    pub affection: f32,
    /// `0.0..=1.0`, how much she trusts them.
    pub trust: f32,
    /// `0.0..=1.0`, grows with time spent together.
    pub familiarity: f32,
    /// `0.0..=1.0`, short-term annoyance, decays over time.
    pub irritation: f32,
    /// Manual nudge set by the owner, `-1.0..=1.0`.
    pub priority_bias: f32,
    pub last_interaction_at: Option<DateTime<Utc>>,
}

impl Relationship {
    pub fn new(user_id: UserId) -> Self {
        Self {
            user_id,
            affection: 0.3,
            trust: 0.3,
            familiarity: 0.0,
            irritation: 0.0,
            priority_bias: 0.0,
            last_interaction_at: None,
        }
    }

    /// Preference score used to order who gets an answer first.
    pub fn preference(&self) -> f32 {
        (self.affection * 0.5 + self.trust * 0.2 + self.familiarity * 0.2 - self.irritation * 0.3
            + self.priority_bias * 0.5)
            .clamp(-1.0, 2.0)
    }
}
