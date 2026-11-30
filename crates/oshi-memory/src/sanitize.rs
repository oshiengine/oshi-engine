//! Keeps system material out of memory.
//!
//! The first line of defence is structural: only `user` and `assistant`
//! messages with a memorable origin ever reach the memory writers. This
//! module is the second line: it strips leftover markup from model output
//! and rejects notes that are about the engine rather than about life.

use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    Empty,
    /// The text talks about engine internals (prompts, tools, scores...).
    SystemContent(String),
}

impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Rejection::Empty => f.write_str("empty after sanitizing"),
            Rejection::SystemContent(why) => write!(f, "system content: {why}"),
        }
    }
}

static TOOL_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?s)<tool_call>.*?(</tool_call>|$)|<function=[^>]*>.*?(</function>|$)|\[TOOL_CALLS\].*$",
    )
    .expect("static regex")
});
static THINK_BLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<think>.*?(</think>|$)").expect("static regex"));
static TEMPLATE_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<\|[a-z_]+\|>|</s>|\[/?INST\]|<start_of_turn>|<end_of_turn>|<\|endoftext\|>")
        .expect("static regex")
});
static ENGINE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^\s*(\[(system|instructions|result of)[^\]]*\].*|system note:.*|note from the system:.*)$")
        .expect("static regex")
});
static JSON_CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)\{\s*"name"\s*:\s*"[^"]+"\s*,\s*"(arguments|parameters)"\s*:.*?\}\s*\}"#)
        .expect("static regex")
});
static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"oshi_[0-9a-f]{12}_[0-9a-f]{32,}|sk-[A-Za-z0-9_\-]{20,}|\b\d{8,10}:[A-Za-z0-9_\-]{35}\b|AIza[0-9A-Za-z_\-]{35}|gh[pousr]_[A-Za-z0-9]{36,}",
    )
    .expect("static regex")
});

/// Phrases that only make sense when talking about the engine itself.
const ENGINE_TERMS: &[&str] = &[
    "system prompt",
    "system note",
    "system message",
    "tool call",
    "tool_call",
    "function call",
    "context window",
    "compaction",
    "the watcher",
    "memory flush",
    "short memory",
    "long memory",
    "long-term memory store",
    "vector memory",
    "stance ledger",
    "agreement score",
    "locked for another",
    "as an ai language model",
    "personality prompt",
    "oshi engine",
    "[redacted]",
];

/// Removes markup the model may have mixed into text, and redacts secrets.
pub fn clean(text: &str) -> String {
    let t = THINK_BLOCK.replace_all(text, "");
    let t = TOOL_BLOCK.replace_all(&t, "");
    let t = JSON_CALL.replace_all(&t, "");
    let t = TEMPLATE_TOKEN.replace_all(&t, "");
    let t = ENGINE_LINE.replace_all(&t, "");
    let t = SECRET.replace_all(&t, "[redacted]");
    let mut out = String::with_capacity(t.len());
    let mut blank = 0;
    for line in t.lines() {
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

/// Returns the engine term found in `text`, if any.
pub fn engine_term(text: &str) -> Option<&'static str> {
    let lower = text.to_lowercase();
    ENGINE_TERMS.iter().copied().find(|t| lower.contains(t))
}

/// Cleans a single memory item and rejects it if it is about the engine.
pub fn sanitize_item(text: &str) -> Result<String, Rejection> {
    let cleaned = clean(text);
    if cleaned.is_empty() {
        return Err(Rejection::Empty);
    }
    if let Some(term) = engine_term(&cleaned) {
        return Err(Rejection::SystemContent(term.to_string()));
    }
    Ok(cleaned)
}

/// Cleans a whole document (short memory, user profile). Lines that talk
/// about the engine are dropped instead of rejecting the document, and so
/// are exact repeats of an earlier line (small models repeat filler lines).
pub fn sanitize_document(text: &str) -> Result<String, Rejection> {
    // She reads these notes every turn; markdown in them leaks into chat.
    let cleaned = clean(text).replace("**", "");
    let mut seen = std::collections::HashSet::new();
    let kept: Vec<&str> = cleaned
        .lines()
        .map(|l| l.trim_start_matches('#').trim_start())
        .filter(|l| engine_term(l).is_none())
        .filter(|l| {
            let key = l.trim().to_lowercase();
            key.is_empty() || seen.insert(key)
        })
        .collect();
    let out = kept.join("\n").trim().to_string();
    if out.is_empty() {
        Err(Rejection::Empty)
    } else {
        Ok(out)
    }
}

/// Text of a chat message as it may be shown to memory writers.
pub fn for_transcript(text: &str) -> String {
    clean(text)
}
