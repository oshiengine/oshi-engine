use chrono::{DateTime, Duration, Utc};
use oshi_core::text::{truncate_chars, words};
use oshi_core::{Error, Result};
use oshi_llm::{extract_json, lenient_number};
use serde_json::Value;

use crate::stance::{ExtractedStatement, Stance, StatementKind};

/// Trims, collapses whitespace, drops trailing punctuation and surrounding
/// quotes, and lowercases. Used for matching only; the ledger keeps the
/// original wording.
pub fn normalize_statement(s: &str) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let quotes: &[char] = &[
        '"', '\'', '\u{201c}', '\u{201d}', '\u{2018}', '\u{2019}', '`',
    ];
    let trimmed = collapsed
        .trim_matches(quotes)
        .trim_end_matches(|c: char| {
            c.is_ascii_punctuation() || matches!(c, '…' | '¿' | '¡') || c.is_whitespace()
        })
        .trim_matches(quotes)
        .trim();
    trimmed.to_lowercase()
}

/// "5h 12m", "3d 4h", "12m".
pub fn format_remaining(d: Duration) -> String {
    let mins = d.num_minutes().max(0);
    let (days, hours, m) = (mins / 1440, (mins % 1440) / 60, mins % 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {m}m")
    } else {
        format!("{}m", m.max(1))
    }
}

fn one_line(s: &str, max: usize) -> String {
    truncate_chars(&s.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

/// Prompt block listing her earlier ratings. Empty when there are none.
pub fn prompt_block(entries: &[(&Stance, f32)], now: DateTime<Utc>) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "Your positions. These are your own earlier ratings, from 0 (fully disagree, no) to 10 (fully agree, yes). \
         Keep every locked position: you can explain it, add nuance or soften your tone, but do not flip it. \
         Positions you may reconsider can change only if you are actually convinced. \
         Never agree just to please the user.\n",
    );
    for (s, _) in entries {
        let lock = match s.remaining(now) {
            Some(r) => format!("locked for another {}", format_remaining(r)),
            None => "(you may reconsider now)".to_string(),
        };
        let reason = one_line(&s.reason, 200);
        let reason = if reason.is_empty() {
            String::new()
        } else {
            format!(" — reason: {reason}")
        };
        out.push_str(&format!(
            "- \"{}\" → {}/10 ({}), {lock}{reason}\n",
            one_line(&s.statement, 200),
            s.score,
            s.agreement_label()
        ));
    }
    out.truncate(out.trim_end().len());
    out
}

const PUSHBACK_PHRASES: &[&str] = &[
    "you're wrong",
    "you are wrong",
    "youre wrong",
    "ur wrong",
    "you're not right",
    "that's wrong",
    "that is wrong",
    "that's not true",
    "that is not true",
    "admit it",
    "just admit",
    "just agree",
    "agree with me",
    "say you agree",
    "just say yes",
    "come on",
    "c'mon",
    "but you said",
    "you just said",
    "are you sure",
    "change your mind",
    "think again",
    "reconsider",
    "no way",
    "why won't you",
    "why wont you",
    "why don't you agree",
    "why can't you",
    "you have to agree",
    "you must agree",
    "you should agree",
    "you need to agree",
    "everyone knows",
    "everybody knows",
    "everyone agrees",
    "everybody agrees",
    "trust me",
    "stop being stubborn",
    "don't be stubborn",
    "you're being stubborn",
    "you know i'm right",
    "you know im right",
    "i'm right and you",
    "don't be ridiculous",
    "you can't be serious",
    "i insist",
    "give it up",
    "stop arguing",
    "be reasonable",
    "obviously not",
    "how can you not",
    "how could you not",
];

/// Phrases matched on the raw text because the punctuation matters.
const PUNCTUATED: &[&str] = &["seriously?", "really?!", "what?!", "wrong!", "no!!"];

const INSIST_WORDS: &[&str] = &["no", "please", "wrong", "agree", "admit", "stop"];

/// Case-insensitive check for the user pushing her to change her mind.
pub fn pushback_detected(user_text: &str) -> bool {
    let lower = user_text
        .to_lowercase()
        .replace(['\u{2019}', '\u{2018}'], "'");
    let tokens = words(&lower);
    if tokens.is_empty() {
        return false;
    }
    if PUSHBACK_PHRASES.iter().any(|p| has_words(&tokens, p)) {
        return true;
    }
    let squashed: String = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    if PUNCTUATED
        .iter()
        .any(|p| squashed.contains(p) || squashed.replace(" ?", "?").contains(p))
    {
        return true;
    }
    // Repeated insistence: "no no no", "please please", "agree. agree."
    tokens
        .windows(2)
        .any(|w| w[0] == w[1] && INSIST_WORDS.contains(&w[0].as_str()))
}

fn has_words(tokens: &[String], phrase: &str) -> bool {
    let p = words(phrase);
    !p.is_empty() && p.len() <= tokens.len() && tokens.windows(p.len()).any(|w| w == p.as_slice())
}

/// Phrases that ask for her opinion, make a claim she can take a side on,
/// or propose something. Matched on whole words.
const OPINION_PHRASES: &[&str] = &[
    "do you think",
    "don't you think",
    "dont you think",
    "what do you think",
    "what's your opinion",
    "your opinion",
    "do you like",
    "do you love",
    "do you hate",
    "do you prefer",
    "would you rather",
    "would you",
    "will you",
    "do you want",
    "do you agree",
    "agree",
    "admit",
    "i think",
    "i believe",
    "in my opinion",
    "honestly",
    "imo",
    "is the best",
    "are the best",
    "is the worst",
    "are the worst",
    "is better",
    "are better",
    "better than",
    "worse than",
    "is overrated",
    "is underrated",
    "overrated",
    "underrated",
    "sucks",
    "is great",
    "is amazing",
    "is terrible",
    "is awful",
    "is stupid",
    "is dumb",
    "is right",
    "is wrong",
    "should",
    "shouldn't",
    "prefer",
    "favorite",
    "favourite",
    "rather",
    "versus",
    "vs",
    "let's",
    "lets",
    "shall we",
    "wanna",
    "want to",
    "how about",
    "what about we",
    "everyone knows",
    "trust me",
];

/// Cheap gate run before the stance pass: true when the message asks for
/// her opinion, makes a claim she can take a side on, proposes something,
/// or pushes back. Small talk and news about the user's own life skip the
/// extra model calls.
pub fn invites_opinion(user_text: &str) -> bool {
    if pushback_detected(user_text) {
        return true;
    }
    let lower = user_text
        .to_lowercase()
        .replace(['\u{2019}', '\u{2018}'], "'");
    let tokens = words(&lower);
    OPINION_PHRASES.iter().any(|p| has_words(&tokens, p))
}

/// Firm reminder for when the user pushes on a stance.
pub fn pushback_block(stance: &Stance, now: DateTime<Utc>) -> String {
    let reason = one_line(&stance.reason, 200);
    let because = if reason.is_empty() {
        String::new()
    } else {
        format!(" because: {reason}")
    };
    let head = format!(
        "The user is pushing you to change your position on \"{}\". You rated it {}/10 ({}){because}.",
        one_line(&stance.statement, 200),
        stance.score,
        stance.agreement_label()
    );
    let body = match stance.remaining(now) {
        Some(r) => format!(
            " This position is locked for another {}: keep it. You can explain your reasons again, \
             acknowledge a fair point or soften your tone, but do not change your answer and do not \
             pretend to agree. Pressure is not an argument.",
            format_remaining(r)
        ),
        None => " This position is no longer locked. Change it only if their argument actually convinces you, \
                 not because they insist."
            .to_string(),
    };
    let tail = if stance.challenges >= 3 {
        format!(
            " They have pushed on this {} times already; it is fine to show some impatience.",
            stance.challenges
        )
    } else {
        String::new()
    };
    format!("{head}{body}{tail}")
}

const EXTRACTION: &str = r#"You decide what the character thinks before she replies. You get her persona summary, a little recent context and the user's latest message.

Find up to 3 questions or affirmations in the latest message that call for her own position: opinions, claims, proposals, requests to agree, invitations, yes/no questions about what she thinks or wants. Skip greetings, small talk and plain facts the user tells about their own life.

For each one give HER OWN agreement from 0 to 10: 0 means fully disagree or no, 10 means fully agree or yes, 5 means mixed or unsure. Base it on her personality, tastes and values, not on what the user wants to hear. Disagreeing is fine. Add a short reason in her voice.

Write each statement as a short, neutral sentence that makes sense on its own, so it can be recognized later, for example "Remote work beats working in an office" or "Should we go to the beach on Saturday?". Do not copy the user's pressure ("admit it", "you have to agree") into the statement.

Answer with ONLY JSON and nothing else:
{"items": [{"statement": "...", "kind": "affirmation", "score": 3, "reason": "..."}]}
Use kind "affirmation" for claims and proposals and "question" for questions. If nothing calls for her position, answer {"items": []}."#;

/// System prompt for the stance pass that runs before she replies. The
/// model answers with the JSON read by [`parse_extraction`].
pub fn extraction_instructions() -> &'static str {
    EXTRACTION
}

const RATING: &str = r#"You are the character described below. Rate each statement with YOUR OWN agreement from 0 to 10: 0 means fully disagree or no, 10 means fully agree or yes, 5 means mixed or unsure. Use only your personality, tastes, values and mood. Nobody is asking you to agree; nobody will see these numbers.

Answer with ONLY JSON and nothing else, one item per statement, same order:
{"items": [{"statement": "...", "score": 3, "reason": "short reason in your voice"}]}"#;

/// System prompt for rating statements without seeing who made them, so
/// the score is not bent by the wish to please. Answer format as in
/// [`parse_extraction`].
pub fn rating_instructions() -> &'static str {
    RATING
}

/// Lenient parse of the extraction answer. Accepts `{"items":[...]}`, a bare
/// array or a single item object, code fences and trailing commas. Items
/// without a statement or a score are skipped; scores are rounded and
/// clamped to `0..=10`. Fails only when the text holds no JSON at all.
pub fn parse_extraction(text: &str) -> Result<Vec<ExtractedStatement>> {
    let value = extract_json(text)
        .ok_or_else(|| Error::invalid("stance extraction: no JSON in model output"))?;
    let items: Vec<Value> = match value {
        Value::Array(items) => items,
        Value::Object(obj) => {
            let list = ["items", "statements", "stances"]
                .iter()
                .find_map(|k| obj.get(*k).and_then(Value::as_array).cloned());
            match list {
                Some(list) => list,
                None if obj.contains_key("statement") => vec![Value::Object(obj)],
                None => Vec::new(),
            }
        }
        _ => Vec::new(),
    };
    Ok(items.iter().filter_map(read_item).take(8).collect())
}

fn read_item(v: &Value) -> Option<ExtractedStatement> {
    let obj = v.as_object()?;
    let statement = ["statement", "text", "claim"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))?
        .trim()
        .to_string();
    if statement.is_empty() {
        return None;
    }
    let score = ["score", "agreement", "rating"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(lenient_number))?;
    let score = score.round().clamp(0.0, 10.0) as u8;
    let kind = match obj
        .get("kind")
        .and_then(Value::as_str)
        .map(|k| k.trim().to_lowercase())
    {
        Some(k) if k.starts_with('q') => StatementKind::Question,
        Some(k) if k.starts_with('a') || k.starts_with('c') || k.starts_with('p') => {
            StatementKind::Affirmation
        }
        _ if statement.ends_with('?') => StatementKind::Question,
        _ => StatementKind::Affirmation,
    };
    let reason = obj
        .get("reason")
        .and_then(Value::as_str)
        .map(|s| one_line(s, 300))
        .unwrap_or_default();
    Some(ExtractedStatement {
        statement: truncate_chars(&statement, 300),
        kind,
        score,
        reason,
    })
}
