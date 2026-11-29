//! Emotional state dynamics and appraisal.
//!
//! [`EmotionEngine`] moves an [`EmotionState`](oshi_core::emotion::EmotionState)
//! through time: emotions decay toward a baseline, appraisals of each
//! exchange push them around, and time alone makes her lonely and bored.
//! Relationship helpers bound how fast she can warm up to or cool down on a
//! user. Every function takes the current time as a parameter, so the same
//! code runs on simulated time.

mod appraisal;
mod engine;
mod json;
mod relationship;

pub use appraisal::{
    Appraisal, RelationshipDelta, appraisal_instructions, heuristic_appraisal, parse_appraisal,
};
pub use engine::{EmotionEngine, OPPOSING, feeling_sentence, stubbornness_modifier};
pub use relationship::{
    IRRITATION_HALF_LIFE_HOURS, MAX_BOND_STEP, MAX_IRRITATION_STEP, apply_relationship,
    decay_relationship,
};
