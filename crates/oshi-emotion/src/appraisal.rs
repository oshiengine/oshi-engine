use std::collections::BTreeMap;

use oshi_core::emotion::Emotion;
use oshi_core::text::words;
use oshi_core::{Error, Result};
use oshi_llm::{extract_json_object, lenient_number};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Emotional effect of one exchange, from her point of view.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Appraisal {
    /// Change per emotion, `-1.0..=1.0`.
    #[serde(default)]
    pub deltas: BTreeMap<Emotion, f32>,
    #[serde(default)]
    pub energy_delta: f32,
    #[serde(default)]
    pub relationship: RelationshipDelta,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Requested change in how she feels about the user. Steps are bounded by
/// [`apply_relationship`](crate::apply_relationship).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RelationshipDelta {
    #[serde(default)]
    pub affection: f32,
    #[serde(default)]
    pub trust: f32,
    #[serde(default)]
    pub irritation: f32,
}

const INSTRUCTIONS: &str = r#"You are the inner voice of a character. Decide how the latest exchange changed HER feelings, judged from her own personality and point of view, not the user's.

You get her persona summary, how she feels right now and the latest exchange.

Answer with ONLY a JSON object and nothing else:
{"emotions": {"joy": 0.1, "anger": -0.05}, "energy": 0.0, "relationship": {"affection": 0.02, "trust": 0.0, "irritation": 0.0}, "reason": "short"}

Rules:
- "emotions" holds changes, not levels. Allowed names: joy, sadness, anger, fear, surprise, disgust, affection, trust, loneliness, stress, boredom, excitement.
- List only emotions that actually changed. Keep changes small, usually between -0.3 and 0.3. Go beyond that only for strong events.
- "energy" is the change in her physical energy, usually 0.
- "relationship" is how her feelings toward this user changed: affection and trust between -0.05 and 0.05, irritation between -0.15 and 0.15.
- "reason" is a few words on why.
- If nothing changed, answer {"emotions": {}, "energy": 0.0, "relationship": {}, "reason": "nothing notable"}."#;

/// System prompt for the background appraisal call. The model answers with
/// the JSON read by [`parse_appraisal`].
pub fn appraisal_instructions() -> &'static str {
    INSTRUCTIONS
}

/// Lenient parse of the appraisal answer. Accepts code fences, prose around
/// the JSON, trailing commas and unknown emotion names (ignored). Values are
/// clamped. Fails only when the text holds no JSON object.
pub fn parse_appraisal(text: &str) -> Result<Appraisal> {
    let value = extract_json_object(text)
        .ok_or_else(|| Error::invalid("appraisal: no JSON object in model output"))?;
    let Value::Object(obj) = value else {
        return Err(Error::invalid("appraisal: expected a JSON object"));
    };
    let mut out = Appraisal::default();

    let emotions = ["emotions", "deltas", "emotion"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_object));
    match emotions {
        Some(map) => read_deltas(map, &mut out.deltas),
        // Some models put emotion names at the top level.
        None => read_deltas(&obj, &mut out.deltas),
    }

    if let Some(e) = ["energy", "energy_delta"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(lenient_number))
    {
        out.energy_delta = (e as f32).clamp(-1.0, 1.0);
    }

    if let Some(rel) = obj.get("relationship").and_then(Value::as_object) {
        let get = |k: &str| rel.get(k).and_then(lenient_number).unwrap_or(0.0) as f32;
        out.relationship = RelationshipDelta {
            affection: get("affection").clamp(-1.0, 1.0),
            trust: get("trust").clamp(-1.0, 1.0),
            irritation: get("irritation").clamp(-1.0, 1.0),
        };
    }

    out.reason = obj
        .get("reason")
        .and_then(Value::as_str)
        .map(|s| oshi_core::text::truncate_chars(s.trim(), 200))
        .filter(|s| !s.is_empty());
    Ok(out)
}

fn read_deltas(map: &serde_json::Map<String, Value>, out: &mut BTreeMap<Emotion, f32>) {
    for (k, v) in map {
        if let (Some(e), Some(n)) = (Emotion::parse(k), lenient_number(v)) {
            out.insert(e, (n as f32).clamp(-1.0, 1.0));
        }
    }
}

struct Rule {
    name: &'static str,
    phrases: &'static [&'static str],
    /// Only counts when the message also addresses her ("you", "your").
    needs_you: bool,
    emotions: &'static [(Emotion, f32)],
    /// Affection, trust, irritation.
    rel: (f32, f32, f32),
}

use Emotion as E;

const RULES: &[Rule] = &[
    Rule {
        name: "compliment",
        phrases: &[
            "beautiful",
            "pretty",
            "cute",
            "gorgeous",
            "adorable",
            "lovely",
            "amazing",
            "awesome",
            "smart",
            "clever",
            "brilliant",
            "funny",
            "sweet",
            "kind",
            "wonderful",
            "perfect",
            "the best",
            "talented",
            "cool",
            "incredible",
        ],
        needs_you: true,
        emotions: &[(E::Joy, 0.15), (E::Affection, 0.08)],
        rel: (0.03, 0.01, -0.02),
    },
    Rule {
        name: "affection",
        phrases: &[
            "love you",
            "love u",
            "miss you",
            "miss u",
            "adore you",
            "like you a lot",
            "care about you",
            "thinking of you",
            "thinking about you",
            "hug",
            "hugs",
            "kiss",
        ],
        needs_you: false,
        emotions: &[(E::Affection, 0.15), (E::Joy, 0.1), (E::Loneliness, -0.15)],
        rel: (0.04, 0.01, -0.02),
    },
    Rule {
        name: "thanks",
        phrases: &[
            "thanks",
            "thank you",
            "thank u",
            "thx",
            "ty",
            "appreciate",
            "grateful",
        ],
        needs_you: false,
        emotions: &[(E::Joy, 0.08), (E::Trust, 0.04)],
        rel: (0.02, 0.02, -0.01),
    },
    Rule {
        name: "insult",
        phrases: &[
            "stupid",
            "idiot",
            "dumb",
            "useless",
            "ugly",
            "annoying",
            "pathetic",
            "loser",
            "moron",
            "worthless",
            "boring",
            "creepy",
            "liar",
            "bitch",
            "crazy",
            "weird",
            "fake",
        ],
        needs_you: true,
        emotions: &[
            (E::Anger, 0.2),
            (E::Sadness, 0.08),
            (E::Joy, -0.1),
            (E::Trust, -0.05),
        ],
        rel: (-0.03, -0.02, 0.12),
    },
    Rule {
        name: "insult",
        phrases: &[
            "shut up",
            "hate you",
            "fuck you",
            "screw you",
            "go away",
            "leave me alone",
            "you suck",
            "get lost",
            "nobody likes you",
            "fuck off",
        ],
        needs_you: false,
        emotions: &[
            (E::Anger, 0.2),
            (E::Sadness, 0.08),
            (E::Joy, -0.1),
            (E::Trust, -0.05),
        ],
        rel: (-0.03, -0.02, 0.12),
    },
    Rule {
        name: "bad news",
        phrases: &[
            "died",
            "passed away",
            "funeral",
            "sad",
            "depressed",
            "crying",
            "cried",
            "lost my",
            "got fired",
            "fired",
            "laid off",
            "sick",
            "hospital",
            "broke up",
            "breakup",
            "dumped",
            "terrible day",
            "awful",
            "horrible",
            "lonely",
            "hurts",
            "anxious",
            "scared",
            "stressed",
            "exhausted",
            "failed",
            "rejected",
            "bad news",
            "bad day",
        ],
        needs_you: false,
        emotions: &[
            (E::Sadness, 0.15),
            (E::Joy, -0.08),
            (E::Affection, 0.04),
            (E::Stress, 0.05),
        ],
        rel: (0.0, 0.01, 0.0),
    },
    Rule {
        name: "excitement",
        phrases: &[
            "guess what",
            "can't wait",
            "cant wait",
            "excited",
            "yay",
            "woohoo",
            "we won",
            "i won",
            "got the job",
            "promoted",
            "promotion",
            "passed my",
            "passed the",
            "engaged",
            "good news",
            "great news",
            "amazing news",
            "finally",
        ],
        needs_you: false,
        emotions: &[
            (E::Excitement, 0.15),
            (E::Joy, 0.1),
            (E::Surprise, 0.05),
            (E::Boredom, -0.1),
        ],
        rel: (0.01, 0.0, 0.0),
    },
    Rule {
        name: "apology",
        phrases: &[
            "sorry",
            "apologize",
            "apologise",
            "my bad",
            "forgive me",
            "my fault",
        ],
        needs_you: false,
        emotions: &[(E::Anger, -0.15), (E::Trust, 0.03), (E::Sadness, -0.03)],
        rel: (0.0, 0.01, -0.1),
    },
    Rule {
        name: "interest in her",
        phrases: &[
            "how are you",
            "how r u",
            "how was your day",
            "how is your day",
            "how's your day",
            "what are you doing",
            "what are you up to",
            "wyd",
            "how do you feel",
            "how are you feeling",
            "tell me about yourself",
            "about you",
            "your day",
            "are you ok",
            "are you okay",
            "did you sleep well",
        ],
        needs_you: false,
        emotions: &[(E::Affection, 0.05), (E::Joy, 0.05), (E::Loneliness, -0.08)],
        rel: (0.01, 0.0, 0.0),
    },
];

const YOU: &[&str] = &["you", "your", "u", "ur", "youre", "yours", "yourself"];
const NEGATIONS: &[&str] = &["not", "never", "no", "t", "dont", "isnt", "arent", "nt"];

/// Small English lexicon used when no model is available. Produces small
/// deltas for compliments, thanks, insults, bad news, excitement, apologies
/// and questions about her. Any message also eases loneliness and boredom.
pub fn heuristic_appraisal(user_text: &str) -> Appraisal {
    let tokens = words(user_text);
    let mut out = Appraisal::default();
    if tokens.is_empty() {
        return out;
    }
    let addressed = tokens.iter().any(|t| YOU.contains(&t.as_str()));
    let mut names: Vec<&str> = Vec::new();
    let mut rel = (0.0f32, 0.0f32, 0.0f32);
    for rule in RULES {
        if rule.needs_you && !addressed {
            continue;
        }
        if names.contains(&rule.name) {
            continue;
        }
        if !rule.phrases.iter().any(|p| contains_phrase(&tokens, p)) {
            continue;
        }
        names.push(rule.name);
        for (e, d) in rule.emotions {
            *out.deltas.entry(*e).or_insert(0.0) += d;
        }
        rel.0 += rule.rel.0;
        rel.1 += rule.rel.1;
        rel.2 += rule.rel.2;
    }
    if user_text.contains("!!") {
        *out.deltas.entry(E::Excitement).or_insert(0.0) += 0.05;
    }
    *out.deltas.entry(E::Loneliness).or_insert(0.0) -= 0.05;
    *out.deltas.entry(E::Boredom).or_insert(0.0) -= 0.05;
    for d in out.deltas.values_mut() {
        *d = d.clamp(-0.3, 0.3);
    }
    out.deltas.retain(|_, d| d.abs() > 1e-4);
    out.relationship = RelationshipDelta {
        affection: rel.0.clamp(-0.05, 0.05),
        trust: rel.1.clamp(-0.05, 0.05),
        irritation: rel.2.clamp(-0.15, 0.15),
    };
    out.reason = Some(if names.is_empty() {
        "heuristic: ordinary message".to_string()
    } else {
        format!("heuristic: {}", names.join(", "))
    });
    out
}

/// True when the word sequence of `phrase` appears in `tokens` and is not
/// directly negated ("not cute", "don't love you").
fn contains_phrase(tokens: &[String], phrase: &str) -> bool {
    let p = words(phrase);
    if p.is_empty() || p.len() > tokens.len() {
        return false;
    }
    (0..=tokens.len() - p.len()).any(|i| {
        tokens[i..i + p.len()] == p[..] && {
            let lo = i.saturating_sub(2);
            !tokens[lo..i]
                .iter()
                .any(|t| NEGATIONS.contains(&t.as_str()))
        }
    })
}
