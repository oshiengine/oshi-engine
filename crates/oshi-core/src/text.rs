//! Text helpers shared by prompt building, memory and the watcher.

/// Rough token estimate without a tokenizer: about four characters per
/// token for Latin text, about one per character for CJK.
pub fn estimate_tokens(s: &str) -> usize {
    let mut latin = 0usize;
    let mut wide = 0usize;
    for c in s.chars() {
        if is_wide(c) {
            wide += 1;
        } else {
            latin += 1;
        }
    }
    latin.div_ceil(4) + wide
}

fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF)
}

/// Cuts a string to at most `max` characters on a char boundary, adding an
/// ellipsis when something was removed.
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Lowercased word tokens, used for cheap lexical similarity.
pub fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

/// Jaccard similarity of the word sets of two strings, `0.0..=1.0`.
pub fn jaccard(a: &str, b: &str) -> f32 {
    use std::collections::BTreeSet;
    let a: BTreeSet<String> = words(a).into_iter().collect();
    let b: BTreeSet<String> = words(b).into_iter().collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let inter = a.intersection(&b).count() as f32;
    let union = a.union(&b).count() as f32;
    if union == 0.0 { 0.0 } else { inter / union }
}

/// Cosine similarity of two vectors. Returns 0 for mismatched or empty input.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        return 0.0;
    }
    dot / (na.sqrt() * nb.sqrt())
}
