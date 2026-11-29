use chrono::{DateTime, Utc};
use oshi_core::emotion::Relationship;

use crate::appraisal::RelationshipDelta;

/// Largest affection or trust change per interaction.
pub const MAX_BOND_STEP: f32 = 0.05;
/// Largest irritation change per interaction.
pub const MAX_IRRITATION_STEP: f32 = 0.15;
/// Irritation half-life in hours.
pub const IRRITATION_HALF_LIFE_HOURS: f32 = 6.0;

/// Applies one interaction to the relationship.
///
/// Irritation first decays from `last_interaction_at` to `now`. Then
/// affection and trust move at most 0.05, irritation at most 0.15, and
/// familiarity grows by `0.01 * (1 - familiarity)`. Sets
/// `last_interaction_at` to `now` (never earlier than the stored value).
pub fn apply_relationship(
    rel: &Relationship,
    d: &RelationshipDelta,
    now: DateTime<Utc>,
) -> Relationship {
    let mut out = decay_relationship(rel, now);
    out.affection = unit(out.affection + step(d.affection, MAX_BOND_STEP));
    out.trust = unit(out.trust + step(d.trust, MAX_BOND_STEP));
    out.irritation = unit(out.irritation + step(d.irritation, MAX_IRRITATION_STEP));
    let fam = unit(out.familiarity);
    out.familiarity = unit(fam + 0.01 * (1.0 - fam));
    out.last_interaction_at = Some(match rel.last_interaction_at {
        Some(prev) if prev > now => prev,
        _ => now,
    });
    out
}

/// Irritation as of `now`, decayed with a six hour half-life since
/// `last_interaction_at`. Does not touch `last_interaction_at`, so treat the
/// result as a view: storing it and decaying again would count the same
/// hours twice.
pub fn decay_relationship(rel: &Relationship, now: DateTime<Utc>) -> Relationship {
    let mut out = rel.clone();
    out.affection = unit(out.affection);
    out.trust = unit(out.trust);
    out.familiarity = unit(out.familiarity);
    out.irritation = unit(out.irritation);
    if let Some(last) = rel.last_interaction_at
        && now > last
    {
        let hours = (now - last).num_milliseconds() as f32 / 3_600_000.0;
        out.irritation = unit(out.irritation * 0.5f32.powf(hours / IRRITATION_HALF_LIFE_HOURS));
    }
    out
}

fn step(v: f32, max: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-max, max)
    } else {
        0.0
    }
}

fn unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}
