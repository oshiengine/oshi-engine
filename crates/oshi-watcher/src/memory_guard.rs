//! Checks on memory writes, so a broken background reply cannot wipe or
//! corrupt what the character remembers.

use oshi_core::text::{jaccard, words};

use crate::incident::{Incident, IncidentKind};
use crate::stream::{artifact_score, detect_loop, find_template_leak};

/// Memory text is held to a stricter garbage limit than chat replies.
const MEMORY_ARTIFACT_LIMIT: f32 = 0.15;
/// Old memories longer than this may not shrink below `MIN_KEEP_RATIO`.
const SHRINK_MIN_OLD_CHARS: usize = 400;
const MIN_KEEP_RATIO: f32 = 0.35;
const LENGTH_SLACK: f32 = 1.1;
/// Loop settings for memory text, looser than for replies because notes
/// repeat short phrases on purpose.
const MEMORY_NGRAM: usize = 8;
const MEMORY_REPEATS: usize = 4;
/// Items at least this similar count as near-duplicates.
const NEAR_DUPLICATE: f32 = 0.85;
const MAX_PAIRWISE_ITEMS: usize = 200;

fn rejected(detail: impl Into<String>) -> Incident {
    Incident::new(IncidentKind::MemoryRejected, detail)
}

/// Validates a rewrite of a memory document (short memory, a profile).
pub fn check_rewrite(old: &str, new: &str, max_chars: usize) -> Result<(), Incident> {
    let old_len = old.trim().chars().count();
    let new_len = new.trim().chars().count();
    if new.trim().is_empty() {
        if old_len > 0 {
            return Err(rejected("rewrite is empty"));
        }
        return Ok(());
    }
    if old.trim() == new.trim() {
        return Ok(());
    }
    if max_chars > 0 && new_len as f32 > max_chars as f32 * LENGTH_SLACK {
        return Err(rejected(format!(
            "rewrite is {new_len} characters, limit is {max_chars}"
        )));
    }
    if old_len > SHRINK_MIN_OLD_CHARS && (new_len as f32) < old_len as f32 * MIN_KEEP_RATIO {
        return Err(rejected(format!(
            "rewrite shrank from {old_len} to {new_len} characters"
        )));
    }
    if let Some(at) = find_template_leak(new) {
        return Err(rejected(format!("template token in rewrite at byte {at}")));
    }
    if let Some(d) = detect_loop(new, MEMORY_NGRAM, MEMORY_REPEATS) {
        return Err(rejected(format!("rewrite repeats itself: {d}")));
    }
    let score = artifact_score(new);
    if score >= MEMORY_ARTIFACT_LIMIT {
        return Err(rejected(format!(
            "rewrite looks garbled ({:.0}% garbage)",
            score * 100.0
        )));
    }
    Ok(())
}

fn near_duplicate(a: &str, b: &str) -> bool {
    let (la, lb) = (a.trim().to_lowercase(), b.trim().to_lowercase());
    if la == lb {
        return true;
    }
    if words(&la).len() >= 4 && words(&lb).len() >= 4 && jaccard(&la, &lb) >= NEAR_DUPLICATE {
        return true;
    }
    la.chars().count() <= 200
        && lb.chars().count() <= 200
        && strsim::normalized_levenshtein(&la, &lb) >= 0.9
}

/// Validates a batch of new memory items: flags broken items and a flood
/// of near-duplicates.
pub fn check_items(items: &[String]) -> Vec<Incident> {
    let mut out = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let t = item.trim();
        if t.is_empty() {
            out.push(rejected(format!("item {} is empty", i + 1)));
            continue;
        }
        if find_template_leak(t).is_some() {
            out.push(rejected(format!(
                "item {} contains a template token",
                i + 1
            )));
        } else if let Some(d) = detect_loop(t, MEMORY_NGRAM, MEMORY_REPEATS) {
            out.push(rejected(format!("item {} repeats itself: {d}", i + 1)));
        } else if t.chars().filter(|c| !c.is_whitespace()).count() >= 12
            && artifact_score(t) >= MEMORY_ARTIFACT_LIMIT
        {
            out.push(rejected(format!("item {} looks garbled", i + 1)));
        }
    }

    let n = items.len().min(MAX_PAIRWISE_ITEMS);
    if n >= 3 {
        let mut dupes = 0usize;
        for i in 1..n {
            if items[i].trim().is_empty() {
                continue;
            }
            if (0..i).any(|j| near_duplicate(&items[i], &items[j])) {
                dupes += 1;
            }
        }
        if dupes >= 3 || (n >= 4 && dupes * 2 >= n) {
            out.push(rejected(format!(
                "{dupes} of {n} items are near-duplicates"
            )));
        }
    }
    out
}
