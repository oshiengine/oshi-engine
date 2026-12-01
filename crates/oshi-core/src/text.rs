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

/// Longest name a person keeps.
pub const MAX_NAME_CHARS: usize = 60;

/// A person's name fit for a prompt heading: one line, no markup or
/// template characters, at most [`MAX_NAME_CHARS`].
pub fn clean_name(name: &str) -> String {
    let flat: String = name
        .chars()
        .filter(|c| !matches!(c, '#' | '{' | '}' | '<' | '>' | '`' | '*' | '[' | ']'))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let one = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    one.chars().take(MAX_NAME_CHARS).collect()
}

/// Trims each line's end, keeps at most one blank line in a row and trims
/// the whole text. Tidies text after parts of it were cut out.
pub fn collapse_blank_lines(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.lines() {
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.trim().to_string()
}

/// `^[a-z0-9][a-z0-9-]{0,39}$`: ids of modules, scenes and Live2D models.
pub fn is_slug(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 40
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// A slug made from a name: lowercase ASCII letters and digits, other
/// runs become one `-`, at most 40 characters. `None` when nothing is left.
pub fn slugify(name: &str) -> Option<String> {
    let mut out = String::new();
    for c in name.trim().chars() {
        let c = match c {
            'à' | 'á' | 'â' | 'ä' | 'å' | 'ã' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c.to_ascii_lowercase(),
        };
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    is_slug(&out).then_some(out)
}

/// Words of a place name for matching: lowercase, accents dropped, `-`
/// and `_` as spaces. "Café-Rosati" gives `["cafe", "rosati"]`.
pub fn fold_words(s: &str) -> Vec<String> {
    let folded: String = s
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ä' | 'å' | 'ã' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        })
        .collect();
    folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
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
