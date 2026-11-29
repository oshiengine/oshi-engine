//! Cheap detectors for broken model output, usable on a stream as it
//! arrives: loops, garbage characters, leaked template tokens, length.

use std::collections::HashMap;

use oshi_core::config::WatcherConfig;

use crate::incident::{Incident, IncidentKind};

/// A single character repeated more than this many times is a loop.
const CHAR_RUN_LIMIT: usize = 40;
/// The same word repeated back to back more than this many times is a loop.
const WORD_RUN_LIMIT: usize = 15;
/// Lines shorter than this are not counted as repeated lines.
const MIN_LINE_CHARS: usize = 10;
/// Character n-gram size for scripts written without spaces.
const CHAR_GRAM: usize = 16;
/// Characters at the end of the text searched for a periodic suffix.
const SUFFIX_WINDOW: usize = 800;
const MAX_PERIOD: usize = 120;
/// Length a 2-3 character block must repeat over, so long laughter passes.
const SHORT_PERIOD_CHARS: usize = 120;

/// Bytes of recent text checked for loops while streaming.
const LOOP_WINDOW_BYTES: usize = 2000;
/// Bytes of recent text checked for artifacts while streaming.
const ARTIFACT_WINDOW_BYTES: usize = 400;
/// Run the heavier checks after this many new characters.
const CHECK_EVERY_CHARS: usize = 48;
/// Minimum non-space characters before the artifact score is trusted.
const MIN_ARTIFACT_CHARS: usize = 24;

/// Chat template tokens that must never appear in a reply.
pub const TEMPLATE_TOKENS: &[&str] = &[
    "<|im_end|>",
    "<|im_start|>",
    "<|eot_id|>",
    "<|eom_id|>",
    "<|end_of_text|>",
    "<|begin_of_text|>",
    "<|start_header_id|>",
    "<|end_header_id|>",
    "<|endoftext|>",
    "<|end|>",
    "<|user|>",
    "<|assistant|>",
    "<|system|>",
    "<|start|>",
    "<|channel|>",
    "<|message|>",
    "<|return|>",
    "</s>",
    "[INST]",
    "[/INST]",
    "<start_of_turn>",
    "<end_of_turn>",
    "<\u{ff5c}end\u{2581}of\u{2581}sentence\u{ff5c}>",
    "<\u{ff5c}begin\u{2581}of\u{2581}sentence\u{ff5c}>",
    "<\u{ff5c}User\u{ff5c}>",
    "<\u{ff5c}Assistant\u{ff5c}>",
    "### Instruction:",
    "### Response:",
];
const LONGEST_TOKEN_BYTES: usize = 32;

/// Watches a streamed reply and reports the first problem it sees.
#[derive(Debug, Clone)]
pub struct StreamMonitor {
    enabled: bool,
    max_reply_chars: usize,
    ngram: usize,
    limit: usize,
    artifact_ratio: f32,
    text: String,
    chars: usize,
    since_check: usize,
    leak_checked: usize,
    incident: Option<Incident>,
}

impl StreamMonitor {
    pub fn new(cfg: &WatcherConfig) -> Self {
        Self {
            enabled: cfg.enabled,
            max_reply_chars: cfg.max_reply_chars,
            ngram: cfg.repetition_ngram,
            limit: cfg.repetition_limit,
            artifact_ratio: cfg.artifact_ratio,
            text: String::new(),
            chars: 0,
            since_check: 0,
            leak_checked: 0,
            incident: None,
        }
    }

    /// Adds a delta. Returns an incident the first time one is found;
    /// later calls return `None`.
    pub fn push(&mut self, delta: &str) -> Option<Incident> {
        if delta.is_empty() {
            return None;
        }
        self.text.push_str(delta);
        let n = delta.chars().count();
        self.chars += n;
        self.since_check += n;
        if !self.enabled || self.incident.is_some() {
            return None;
        }
        let found = self.check_incremental(delta.contains('\n'));
        if let Some(i) = &found {
            self.incident = Some(i.clone());
        }
        found
    }

    fn check_incremental(&mut self, newline: bool) -> Option<Incident> {
        if self.max_reply_chars > 0 && self.chars > self.max_reply_chars {
            return Some(too_long(self.chars, self.max_reply_chars));
        }
        let from = floor_boundary(
            &self.text,
            self.leak_checked.saturating_sub(LONGEST_TOKEN_BYTES),
        );
        self.leak_checked = self.text.len();
        if let Some(i) = find_template_leak(&self.text[from..]) {
            return Some(leak(&self.text, from + i));
        }
        if self.since_check < CHECK_EVERY_CHARS && !newline {
            return None;
        }
        self.since_check = 0;
        let window = tail(&self.text, LOOP_WINDOW_BYTES);
        if let Some(d) = detect_loop(window, self.ngram, self.limit) {
            return Some(Incident::new(IncidentKind::Loop, d));
        }
        let window = tail(&self.text, ARTIFACT_WINDOW_BYTES);
        if non_space(window) >= MIN_ARTIFACT_CHARS {
            let score = artifact_score(window);
            if score >= self.artifact_ratio {
                return Some(artifact(score));
            }
        }
        None
    }

    /// Full check of the finished reply, including emptiness.
    pub fn check_final(&self) -> Option<Incident> {
        if !self.enabled {
            return None;
        }
        if self.text.trim().is_empty() {
            return Some(Incident::new(IncidentKind::EmptyReply, "reply is empty"));
        }
        if self.max_reply_chars > 0 && self.chars > self.max_reply_chars {
            return Some(too_long(self.chars, self.max_reply_chars));
        }
        if let Some(i) = find_template_leak(&self.text) {
            return Some(leak(&self.text, i));
        }
        if let Some(d) = detect_loop(&self.text, self.ngram, self.limit) {
            return Some(Incident::new(IncidentKind::Loop, d));
        }
        if non_space(&self.text) >= MIN_ARTIFACT_CHARS.min(12) {
            let score = artifact_score(&self.text);
            if score >= self.artifact_ratio {
                return Some(artifact(score));
            }
        }
        None
    }

    /// Everything pushed so far.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn char_count(&self) -> usize {
        self.chars
    }

    /// The incident reported by [`push`](Self::push), if any.
    pub fn incident(&self) -> Option<&Incident> {
        self.incident.as_ref()
    }

    /// Clears the text for a retry, keeping the settings.
    pub fn reset(&mut self) {
        self.text.clear();
        self.chars = 0;
        self.since_check = 0;
        self.leak_checked = 0;
        self.incident = None;
    }
}

fn too_long(chars: usize, max: usize) -> Incident {
    Incident::new(
        IncidentKind::TooLong,
        format!("reply is {chars} characters, limit is {max}"),
    )
}

fn leak(text: &str, at: usize) -> Incident {
    let token = TEMPLATE_TOKENS
        .iter()
        .find(|t| text[at..].starts_with(**t))
        .copied()
        .unwrap_or("template token");
    Incident::new(
        IncidentKind::TemplateLeak,
        format!("`{token}` at byte {at}"),
    )
}

fn artifact(score: f32) -> Incident {
    Incident::new(
        IncidentKind::Artifact,
        format!("{:.0}% of the recent output is garbage", score * 100.0),
    )
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The last `bytes` bytes of `s`, cut on a char boundary.
fn tail(s: &str, bytes: usize) -> &str {
    let mut start = s.len().saturating_sub(bytes);
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    &s[start..]
}

fn non_space(s: &str) -> usize {
    s.chars().filter(|c| !c.is_whitespace()).count()
}

/// Byte index of the first leaked chat-template token.
pub fn find_template_leak(text: &str) -> Option<usize> {
    TEMPLATE_TOKENS.iter().filter_map(|t| text.find(t)).min()
}

/// Looks for repetition and returns a short description when found.
///
/// Flags a word `ngram` repeated `limit` times, the same line repeated
/// `limit` times, one character repeated more than 40 times, one word
/// repeated back to back more than 15 times, a 16-character sequence
/// repeated `limit` times in unspaced scripts, and a short period
/// repeating across the end of the text.
pub fn detect_loop(text: &str, ngram: usize, limit: usize) -> Option<String> {
    let limit = limit.max(2);
    char_run(text)
        .or_else(|| repeated_lines(text, limit))
        .or_else(|| word_loops(text, ngram, limit))
        .or_else(|| char_grams(text, limit))
        .or_else(|| periodic_suffix(text, limit))
}

fn char_run(text: &str) -> Option<String> {
    let mut prev = None;
    let mut run = 0usize;
    for c in text.chars() {
        if Some(c) == prev {
            run += 1;
            if run > CHAR_RUN_LIMIT {
                let shown = if c.is_whitespace() {
                    "whitespace".to_string()
                } else {
                    format!("`{c}`")
                };
                return Some(format!(
                    "character {shown} repeated more than {CHAR_RUN_LIMIT} times"
                ));
            }
        } else {
            prev = Some(c);
            run = 1;
        }
    }
    None
}

fn repeated_lines(text: &str, limit: usize) -> Option<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for line in text.lines() {
        let l = line.trim();
        if l.chars().count() < MIN_LINE_CHARS || !l.chars().any(char::is_alphanumeric) {
            continue;
        }
        let c = counts.entry(l).or_insert(0);
        *c += 1;
        if *c >= limit {
            return Some(format!(
                "line \"{}\" repeated {c} times",
                oshi_core::text::truncate_chars(l, 60)
            ));
        }
    }
    None
}

fn normalized_words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

fn word_loops(text: &str, ngram: usize, limit: usize) -> Option<String> {
    let words = normalized_words(text);
    let mut run = 1usize;
    for i in 1..words.len() {
        if words[i] == words[i - 1] {
            run += 1;
            if run > WORD_RUN_LIMIT {
                return Some(format!(
                    "word \"{}\" repeated {run} times in a row",
                    words[i]
                ));
            }
        } else {
            run = 1;
        }
    }
    let n = ngram.max(2);
    if words.len() < n * limit {
        return None;
    }
    let mut seen: HashMap<&[String], (usize, usize)> = HashMap::new();
    for i in 0..=words.len() - n {
        let gram = &words[i..i + n];
        if gram.iter().all(|w| *w == gram[0]) {
            continue;
        }
        let entry = seen.entry(gram).or_insert((0, usize::MAX));
        if entry.1 == usize::MAX || i >= entry.1 + n {
            entry.0 += 1;
            entry.1 = i;
            if entry.0 >= limit {
                return Some(format!(
                    "phrase \"{}\" repeated {} times",
                    gram.join(" "),
                    entry.0
                ));
            }
        }
    }
    None
}

/// Repeated character n-grams, for languages without spaces between words.
fn char_grams(text: &str, limit: usize) -> Option<String> {
    let chars: Vec<char> = text.chars().filter(|c| c.is_alphanumeric()).collect();
    if chars.len() < CHAR_GRAM * limit {
        return None;
    }
    let wide = chars.iter().filter(|c| is_unspaced_script(**c)).count();
    if wide * 2 < chars.len() {
        return None;
    }
    let mut seen: HashMap<&[char], (usize, usize)> = HashMap::new();
    for i in 0..=chars.len() - CHAR_GRAM {
        let gram = &chars[i..i + CHAR_GRAM];
        let entry = seen.entry(gram).or_insert((0, usize::MAX));
        if entry.1 == usize::MAX || i >= entry.1 + CHAR_GRAM {
            entry.0 += 1;
            entry.1 = i;
            if entry.0 >= limit {
                let shown: String = gram.iter().collect();
                return Some(format!("sequence \"{shown}\" repeated {} times", entry.0));
            }
        }
    }
    None
}

/// A short block repeating across the end of the text, like
/// `abcabcabc...` or a sentence printed over and over.
fn periodic_suffix(text: &str, limit: usize) -> Option<String> {
    let chars: Vec<char> = {
        let all: Vec<char> = text.chars().collect();
        let start = all.len().saturating_sub(SUFFIX_WINDOW);
        all[start..].to_vec()
    };
    let n = chars.len();
    if n < 60 {
        return None;
    }
    for p in 2..=MAX_PERIOD.min(n / 3) {
        let block = &chars[n - p..];
        // "haha" is "ha" twice; only judge a block at its smallest period.
        if !is_primitive(block) || block.iter().all(|c| c.is_whitespace()) {
            continue;
        }
        let mut run = 0usize;
        let mut i = n - 1;
        while i >= p && chars[i] == chars[i - p] {
            run += 1;
            i -= 1;
        }
        let total = run + p;
        let reps = total / p;
        let looped = if p <= 3 {
            total >= SHORT_PERIOD_CHARS
        } else {
            reps > limit && total >= 60
        };
        let block: String = block.iter().collect();
        if looped {
            return Some(format!(
                "\"{}\" repeated {reps} times at the end",
                oshi_core::text::truncate_chars(block.trim(), 40)
            ));
        }
    }
    None
}

/// True when `block` is not a repetition of a shorter block.
fn is_primitive(block: &[char]) -> bool {
    let p = block.len();
    !(1..p).any(|d| p.is_multiple_of(d) && (d..p).all(|j| block[j] == block[j - d]))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Script {
    Latin,
    Greek,
    Cyrillic,
    Armenian,
    Hebrew,
    Arabic,
    Indic,
    Thai,
    SoutheastAsian,
    Georgian,
    Hangul,
    Cjk,
    Ethiopic,
    Other,
}

fn script(c: char) -> Option<Script> {
    if !c.is_alphabetic() {
        return None;
    }
    let u = c as u32;
    Some(match u {
        0x41..=0x5A
        | 0x61..=0x7A
        | 0xC0..=0x24F
        | 0x250..=0x2AF
        | 0x1E00..=0x1EFF
        | 0xFF21..=0xFF5A => Script::Latin,
        0x370..=0x3FF | 0x1F00..=0x1FFF => Script::Greek,
        0x400..=0x52F | 0x1C80..=0x1C8F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => Script::Cyrillic,
        0x530..=0x58F => Script::Armenian,
        0x590..=0x5FF => Script::Hebrew,
        0x600..=0x6FF | 0x750..=0x77F | 0x8A0..=0x8FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => {
            Script::Arabic
        }
        0x900..=0xDFF => Script::Indic,
        0xE00..=0xE7F => Script::Thai,
        0xE80..=0xEFF | 0x1000..=0x109F | 0x1780..=0x17FF => Script::SoutheastAsian,
        0x10A0..=0x10FF => Script::Georgian,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => Script::Hangul,
        0x3040..=0x30FF
        | 0x31F0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0xFF66..=0xFF9F
        | 0x20000..=0x2FFFF => Script::Cjk,
        0x1200..=0x139F => Script::Ethiopic,
        _ => Script::Other,
    })
}

/// Scripts normally written without spaces between words.
fn is_unspaced(s: Script) -> bool {
    matches!(s, Script::Cjk | Script::Thai | Script::SoutheastAsian)
}

fn is_unspaced_script(c: char) -> bool {
    script(c).is_some_and(is_unspaced)
}

fn is_private_use(c: char) -> bool {
    matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD)
}

fn is_zero_width(c: char) -> bool {
    matches!(
        c,
        '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{180E}'
    )
}

fn is_combining(c: char) -> bool {
    matches!(c as u32, 0x300..=0x36F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// Share of non-space characters that look like garbage, `0.0..=1.0`.
///
/// Counts U+FFFD, control characters other than `\n\t\r`, private-use
/// characters, runs of zero-width characters, combining marks stacked
/// more than two deep, words over 40 characters that mix scripts, and
/// stretches of short fragments alternating between four or more scripts.
pub fn artifact_score(text: &str) -> f32 {
    let chars: Vec<char> = text.chars().collect();
    let total = chars.iter().filter(|c| !c.is_whitespace()).count();
    if total == 0 {
        return 0.0;
    }
    let mut bad = vec![false; chars.len()];

    let mut zw_run = 0usize;
    let mut marks = 0usize;
    for (i, &c) in chars.iter().enumerate() {
        if c == '\u{FFFD}'
            || (c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
            || is_private_use(c)
        {
            bad[i] = true;
        }
        if is_zero_width(c) {
            zw_run += 1;
            if zw_run >= 2 {
                bad[i] = true;
                bad[i - 1] = true;
            }
        } else {
            zw_run = 0;
        }
        if is_combining(c) {
            marks += 1;
            if marks > 2 {
                bad[i] = true;
            }
        } else {
            marks = 0;
        }
    }

    mark_mixed_words(&chars, &mut bad);
    mark_script_soup(&chars, &mut bad);

    let garbage = chars
        .iter()
        .zip(&bad)
        .filter(|(c, b)| **b && !c.is_whitespace())
        .count();
    (garbage as f32 / total as f32).min(1.0)
}

/// Words over 40 characters mixing three scripts, or two spaced scripts
/// that switch back and forth.
fn mark_mixed_words(chars: &[char], bad: &mut [bool]) {
    let mut start = 0;
    while start < chars.len() {
        while start < chars.len() && chars[start].is_whitespace() {
            start += 1;
        }
        let mut end = start;
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        if end - start > 40 {
            let mut classes: Vec<Script> = Vec::new();
            let mut switches = 0;
            let mut last: Option<Script> = None;
            for &c in &chars[start..end] {
                if let Some(s) = script(c) {
                    if !classes.contains(&s) {
                        classes.push(s);
                    }
                    if last.is_some_and(|l| l != s) {
                        switches += 1;
                    }
                    last = Some(s);
                }
            }
            let garbage = classes.len() >= 3
                || (classes.len() == 2
                    && !classes.iter().any(|s| is_unspaced(*s))
                    && switches >= 3);
            if garbage {
                bad[start..end].iter_mut().for_each(|b| *b = true);
            }
        }
        start = end;
    }
}

/// Short letter fragments jumping between many scripts.
fn mark_script_soup(chars: &[char], bad: &mut [bool]) {
    const WINDOW: usize = 8;
    const MIN_SCRIPTS: usize = 4;
    const MAX_MEDIAN_LEN: usize = 4;
    // (start, end, script) for maximal same-script letter runs.
    let mut segs: Vec<(usize, usize, Script)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let Some(s) = script(chars[i]) else {
            i += 1;
            continue;
        };
        let start = i;
        while i < chars.len() && script(chars[i]) == Some(s) {
            i += 1;
        }
        segs.push((start, i, s));
    }
    if segs.len() < 5 {
        return;
    }
    let w = WINDOW.min(segs.len());
    for win in segs.windows(w) {
        let mut scripts: Vec<Script> = win.iter().map(|s| s.2).collect();
        scripts.sort();
        scripts.dedup();
        if scripts.len() < MIN_SCRIPTS {
            continue;
        }
        let mut lens: Vec<usize> = win.iter().map(|s| s.1 - s.0).collect();
        lens.sort_unstable();
        if lens[lens.len() / 2] > MAX_MEDIAN_LEN {
            continue;
        }
        for &(a, b, _) in win {
            bad[a..b].iter_mut().for_each(|x| *x = true);
        }
    }
}
