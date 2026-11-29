use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use oshi_core::character::CharacterProfile;
use oshi_core::config::EmotionConfig;
use oshi_core::emotion::{Emotion, EmotionState};

use crate::appraisal::Appraisal;

/// Energy half-life when moving toward the target given by the life simulation.
const ENERGY_HALF_LIFE_MINUTES: f32 = 120.0;
/// Largest change one update can make to a single emotion.
const MAX_STEP: f32 = 0.5;

/// Opposing pairs: when the first emotion rises by `x`, the second falls by
/// `x * factor`. There is no "calm" emotion, so calming down is modelled as
/// anger and stress falling when joy or trust rise.
///
/// | rises       | falls       | factor |
/// |-------------|-------------|--------|
/// | joy         | sadness     | 0.5    |
/// | joy         | anger       | 0.25   |
/// | joy         | stress      | 0.2    |
/// | sadness     | joy         | 0.5    |
/// | trust       | fear        | 0.4    |
/// | trust       | anger       | 0.2    |
/// | fear        | trust       | 0.25   |
/// | anger       | joy         | 0.3    |
/// | anger       | trust       | 0.15   |
/// | excitement  | boredom     | 0.6    |
/// | boredom     | excitement  | 0.5    |
/// | affection   | loneliness  | 0.6    |
/// | loneliness  | joy         | 0.2    |
/// | disgust     | affection   | 0.2    |
pub const OPPOSING: &[(Emotion, Emotion, f32)] = &[
    (Emotion::Joy, Emotion::Sadness, 0.5),
    (Emotion::Joy, Emotion::Anger, 0.25),
    (Emotion::Joy, Emotion::Stress, 0.2),
    (Emotion::Sadness, Emotion::Joy, 0.5),
    (Emotion::Trust, Emotion::Fear, 0.4),
    (Emotion::Trust, Emotion::Anger, 0.2),
    (Emotion::Fear, Emotion::Trust, 0.25),
    (Emotion::Anger, Emotion::Joy, 0.3),
    (Emotion::Anger, Emotion::Trust, 0.15),
    (Emotion::Excitement, Emotion::Boredom, 0.6),
    (Emotion::Boredom, Emotion::Excitement, 0.5),
    (Emotion::Affection, Emotion::Loneliness, 0.6),
    (Emotion::Loneliness, Emotion::Joy, 0.2),
    (Emotion::Disgust, Emotion::Affection, 0.2),
];

/// Emotion dynamics for one character.
#[derive(Debug, Clone)]
pub struct EmotionEngine {
    half_life_minutes: f32,
    baseline: BTreeMap<Emotion, f32>,
    volatility: f32,
    sociability: f32,
}

impl EmotionEngine {
    /// Unknown names in `cfg.baseline` are ignored.
    pub fn new(cfg: &EmotionConfig, profile: &CharacterProfile) -> Self {
        let baseline = cfg
            .baseline
            .iter()
            .filter_map(|(name, v)| Some((Emotion::parse(name)?, unit(*v)?)))
            .collect();
        let half_life_minutes = if cfg.half_life_minutes.is_finite() && cfg.half_life_minutes > 0.0
        {
            cfg.half_life_minutes
        } else {
            90.0
        };
        Self {
            half_life_minutes,
            baseline,
            volatility: unit(profile.volatility).unwrap_or(0.5),
            sociability: unit(profile.sociability).unwrap_or(0.5),
        }
    }

    /// Multiplier applied to appraisal deltas: `0.4 + 0.8 * volatility`.
    pub fn reactivity(&self) -> f32 {
        0.4 + 0.8 * self.volatility
    }

    /// Resting state with energy 0.7.
    pub fn baseline(&self, at: DateTime<Utc>) -> EmotionState {
        let mut s = EmotionState {
            levels: BTreeMap::new(),
            energy: 0.7,
            updated_at: at,
        };
        for (e, v) in &self.baseline {
            s.set(*e, *v);
        }
        s
    }

    fn base(&self, e: Emotion) -> f32 {
        self.baseline.get(&e).copied().unwrap_or(0.0)
    }

    /// Exponential decay of each emotion toward baseline over
    /// `now - state.updated_at`. Energy moves toward `energy_target` with a
    /// two hour half-life. Returns an unchanged clone when `now` is before
    /// `updated_at`.
    pub fn decay(
        &self,
        state: &EmotionState,
        now: DateTime<Utc>,
        energy_target: Option<f32>,
    ) -> EmotionState {
        if now < state.updated_at {
            return state.clone();
        }
        let minutes = (now - state.updated_at).num_milliseconds() as f32 / 60_000.0;
        let k = 0.5f32.powf(minutes / self.half_life_minutes);
        let mut out = state.clone();
        for e in Emotion::ALL {
            let b = self.base(e);
            let cur = unit(state.get(e)).unwrap_or(b);
            out.set(e, b + (cur - b) * k);
        }
        let energy = unit(state.energy).unwrap_or(0.7);
        out.energy = match energy_target.and_then(unit) {
            Some(target) => {
                let ke = 0.5f32.powf(minutes / ENERGY_HALF_LIFE_MINUTES);
                target + (energy - target) * ke
            }
            None => energy,
        };
        out.updated_at = now;
        out
    }

    /// Decays to `now`, then applies the appraisal.
    ///
    /// Each delta is scaled by [`reactivity`](Self::reactivity) and saturates:
    /// a rise is multiplied by `1 - level`, a fall by `level`. No emotion
    /// moves more than 0.5 in one update. Rises then push their opposites
    /// down following [`OPPOSING`]. `energy_delta` is added to energy.
    pub fn apply(
        &self,
        state: &EmotionState,
        appraisal: &Appraisal,
        now: DateTime<Utc>,
    ) -> EmotionState {
        let mut out = self.decay(state, now, None);
        let before = out.clone();
        let r = self.reactivity();
        let mut rises: BTreeMap<Emotion, f32> = BTreeMap::new();
        for (e, d) in &appraisal.deltas {
            if !d.is_finite() {
                continue;
            }
            let level = before.get(*e);
            let scaled = d.clamp(-1.0, 1.0) * r;
            let change = if scaled >= 0.0 {
                scaled * (1.0 - level)
            } else {
                scaled * level
            }
            .clamp(-MAX_STEP, MAX_STEP);
            out.set(*e, level + change);
            if change > 0.0 {
                rises.insert(*e, change);
            }
        }
        for (src, dst, factor) in OPPOSING {
            if let Some(rise) = rises.get(src) {
                let cur = out.get(*dst);
                out.set(*dst, cur - rise * factor);
            }
        }
        if appraisal.energy_delta.is_finite() {
            out.energy = (out.energy + appraisal.energy_delta.clamp(-1.0, 1.0)).clamp(0.0, 1.0);
        }
        out
    }

    /// Effect of time without contact, for the life tick. Decays to `now`
    /// first (without an energy target, so call [`decay`](Self::decay) with
    /// the target before this when energy matters).
    ///
    /// Loneliness gets a floor of `(0.25 + 0.6 * sociability) * (1 - e^(-h/10))`
    /// and boredom a floor of `(0.2 + 0.2 * sociability) * (1 - e^(-h/6))`,
    /// where `h` is `hours_alone`. The floors only depend on `h`, so the result
    /// does not depend on how often the tick runs.
    pub fn idle_drift(
        &self,
        state: &EmotionState,
        hours_alone: f32,
        now: DateTime<Utc>,
    ) -> EmotionState {
        let mut out = self.decay(state, now, None);
        let h = if hours_alone.is_finite() {
            hours_alone.max(0.0)
        } else {
            0.0
        };
        let lonely_cap = 0.25 + 0.6 * self.sociability;
        let lonely = lonely_cap * (1.0 - (-h / 10.0).exp());
        let bored_cap = 0.2 + 0.2 * self.sociability;
        let bored = bored_cap * (1.0 - (-h / 6.0).exp());
        if out.get(Emotion::Loneliness) < lonely {
            out.set(Emotion::Loneliness, lonely);
        }
        if out.get(Emotion::Boredom) < bored {
            out.set(Emotion::Boredom, bored);
        }
        out
    }

    /// System prompt block describing her current mood in plain words.
    pub fn prompt_block(&self, state: &EmotionState) -> String {
        format!(
            "How you feel right now: {}. ({})\n\
             Let this color your tone and word choice. Never state numbers or levels. \
             Don't announce your feelings unless it comes up naturally.",
            feeling_sentence(state),
            state.describe()
        )
    }
}

/// Plain-language mood such as "quite happy and a little stressed, and tired".
pub fn feeling_sentence(state: &EmotionState) -> String {
    let mut items: Vec<(Emotion, f32)> = state
        .levels
        .iter()
        .filter(|(_, v)| **v >= 0.15)
        .map(|(e, v)| (*e, *v))
        .collect();
    items.sort_by(|a, b| b.1.total_cmp(&a.1));
    let parts: Vec<String> = items
        .iter()
        .take(3)
        .map(|(e, v)| {
            let q = if *v >= 0.7 {
                "very"
            } else if *v >= 0.4 {
                "quite"
            } else {
                "a little"
            };
            format!("{q} {}", adjective(*e))
        })
        .collect();
    let mood = match parts.len() {
        0 => "calm and even".to_string(),
        1 => parts[0].clone(),
        _ => {
            let (last, rest) = parts.split_last().unwrap_or((&parts[0], &[]));
            format!("{} and {last}", rest.join(", "))
        }
    };
    let energy = if state.energy < 0.25 {
        "exhausted"
    } else if state.energy < 0.45 {
        "tired"
    } else if state.energy > 0.8 {
        "full of energy"
    } else {
        "rested"
    };
    format!("{mood}; physically you feel {energy}")
}

fn adjective(e: Emotion) -> &'static str {
    match e {
        Emotion::Joy => "happy",
        Emotion::Sadness => "sad",
        Emotion::Anger => "annoyed",
        Emotion::Fear => "anxious",
        Emotion::Surprise => "surprised",
        Emotion::Disgust => "put off",
        Emotion::Affection => "affectionate",
        Emotion::Trust => "at ease",
        Emotion::Loneliness => "lonely",
        Emotion::Stress => "stressed",
        Emotion::Boredom => "bored",
        Emotion::Excitement => "excited",
    }
}

/// Multiplier for stance lock timers:
/// `1 + 0.8*anger + 0.4*stress + 0.3*disgust + 0.4*max(arousal, 0) - 0.3*joy - 0.2*affection`,
/// clamped to `0.5..=2.5`.
pub fn stubbornness_modifier(state: &EmotionState) -> f32 {
    let m = 1.0
        + 0.8 * state.get(Emotion::Anger)
        + 0.4 * state.get(Emotion::Stress)
        + 0.3 * state.get(Emotion::Disgust)
        + 0.4 * state.arousal().max(0.0)
        - 0.3 * state.get(Emotion::Joy)
        - 0.2 * state.get(Emotion::Affection);
    if m.is_finite() {
        m.clamp(0.5, 2.5)
    } else {
        1.0
    }
}

fn unit(v: f32) -> Option<f32> {
    v.is_finite().then(|| v.clamp(0.0, 1.0))
}
