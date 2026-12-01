//! Background memory jobs that need the LLM: extracting memories from a
//! conversation, rewriting the short memory, updating user profiles and
//! summarizing a session for compaction.
//!
//! Inputs are transcripts built only from memorable messages, so engine
//! text never reaches these prompts in the first place.

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use oshi_core::Result;
use oshi_core::ids::{ChatId, UserId};
use oshi_core::platform::Platform;
use oshi_core::prompts::PromptLibrary;
use oshi_llm::{ChatMessage, ModelHandle};
use oshi_store::memories::MemoryKind;
use serde::{Deserialize, Serialize};

use crate::long::MemoryDraft;
use crate::sanitize;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptLine {
    pub at: DateTime<Utc>,
    pub platform: Platform,
    pub speaker: String,
    pub text: String,
}

/// `[Sun 29 Nov 2026 20:14 · telegram] Ana: hello`
pub fn render_transcript(lines: &[TranscriptLine], tz: chrono_tz::Tz) -> String {
    let mut out = String::new();
    for l in lines {
        let t = l.at.with_timezone(&tz);
        out.push_str(&format!(
            "[{} · {}] {}: {}\n",
            t.format("%a %-d %b %Y %H:%M"),
            l.platform,
            l.speaker,
            sanitize::for_transcript(&l.text)
        ));
    }
    out
}

/// The week around `at` with dates, so a model can turn "on saturday"
/// into a date without counting. Each weekday shows up once:
/// `yesterday Fri 4 Dec 2026, today Sat 5 Dec 2026, tomorrow Sun 6 Dec 2026, Mon 7 Dec 2026, ...`
pub fn calendar(at: DateTime<Utc>, tz: chrono_tz::Tz) -> String {
    let today = at.with_timezone(&tz).date_naive();
    let day = |d: NaiveDate| d.format("%a %-d %b %Y").to_string();
    let mut parts = Vec::new();
    for offset in -1i64..=5 {
        let d = today + chrono::Duration::days(offset);
        parts.push(match offset {
            -1 => format!("yesterday {}", day(d)),
            0 => format!("today {}", day(d)),
            1 => format!("tomorrow {}", day(d)),
            _ => day(d),
        });
    }
    parts.join(", ")
}

/// Memories kept from one consolidation at most.
const MAX_ITEMS: usize = 6;

#[derive(Debug, Deserialize)]
struct RawMemory {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    importance: Option<f32>,
    #[serde(default)]
    about_user: Option<bool>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

pub struct ExtractInput<'a> {
    pub name: &'a str,
    pub user_name: &'a str,
    pub user_id: Option<UserId>,
    /// Current profile text, so known facts are not stored again.
    pub known: &'a str,
    pub lines: &'a [TranscriptLine],
    pub tz: chrono_tz::Tz,
    pub platform: Option<Platform>,
    pub chat_id: Option<ChatId>,
}

pub async fn extract_memories(
    llm: &ModelHandle,
    prompts: &PromptLibrary,
    input: ExtractInput<'_>,
) -> Result<Vec<MemoryDraft>> {
    if input.lines.is_empty() {
        return Ok(Vec::new());
    }
    let known = if input.known.trim().is_empty() {
        "(nothing yet)"
    } else {
        input.known
    };
    let days = input
        .lines
        .last()
        .map(|l| calendar(l.at, input.tz))
        .unwrap_or_default();
    let system = prompts.render(
        "memory_extract",
        &[
            ("name", input.name),
            ("user", input.user_name),
            ("known", known),
            ("calendar", &days),
        ],
    );
    let transcript = render_transcript(input.lines, input.tz);
    let value = llm.complete_json(&system, &transcript).await?;
    let items: Vec<RawMemory> = value
        .get("memories")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .unwrap_or_default()
        .unwrap_or_default();
    let fallback_time = input.lines.last().map(|l| l.at);
    let user_lower = input.user_name.to_lowercase();
    let mut out = Vec::new();
    for m in items.into_iter().take(24) {
        if m.content.trim().is_empty() {
            continue;
        }
        // Small models mark facts about the user as global; a memory that
        // names them stays theirs, so it never comes up with someone else.
        let names_user = user_lower.trim().chars().count() >= 3
            && m.content.to_lowercase().contains(user_lower.trim());
        let happened_at = m
            .date
            .as_deref()
            .and_then(|d| NaiveDate::parse_from_str(d.trim(), "%Y-%m-%d").ok())
            .and_then(|d| d.and_hms_opt(12, 0, 0))
            .and_then(|dt| input.tz.from_local_datetime(&dt).earliest())
            .map(|t| t.with_timezone(&Utc))
            .or(fallback_time);
        out.push(MemoryDraft {
            kind: MemoryKind::parse(&m.kind),
            content: m.content.trim().to_string(),
            importance: m.importance.unwrap_or(0.5).clamp(0.0, 1.0),
            user_id: if m.about_user.unwrap_or(true) || names_user {
                input.user_id
            } else {
                None
            },
            happened_at,
            tags: m.tags.into_iter().take(6).collect(),
            platform: input.platform.clone(),
            chat_id: input.chat_id,
        });
    }
    // Small models list every line of a chat; keep the ones that matter most.
    if out.len() > MAX_ITEMS {
        out.sort_by(|a, b| b.importance.total_cmp(&a.importance));
        out.truncate(MAX_ITEMS);
    }
    Ok(out)
}

/// Someone named in a conversation, after the checks in [`extract_people`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersonDraft {
    /// As written in the conversation.
    pub name: String,
    /// Who they are, in a few words; may be empty.
    pub relation: String,
    /// Only she named them, in her own lines.
    pub by_her: bool,
    /// Something new about them, one sentence; may be empty.
    pub note: String,
}

#[derive(Debug, Deserialize)]
struct RawPerson {
    #[serde(default)]
    name: String,
    #[serde(default)]
    relation: String,
    #[serde(default)]
    note: String,
}

/// People kept from one conversation at most.
pub const MAX_PEOPLE: usize = 5;

/// Words that name a role, not a person.
const ROLE_WORDS: &[&str] = &[
    "mom",
    "mum",
    "mother",
    "mommy",
    "mama",
    "mamma",
    "dad",
    "father",
    "daddy",
    "papa",
    "papà",
    "sister",
    "brother",
    "sis",
    "bro",
    "boss",
    "friend",
    "friends",
    "girlfriend",
    "boyfriend",
    "wife",
    "husband",
    "partner",
    "grandma",
    "grandpa",
    "granny",
    "nonna",
    "nonno",
    "aunt",
    "uncle",
    "cousin",
    "son",
    "daughter",
    "baby",
    "kid",
    "kids",
    "everyone",
    "someone",
    "nobody",
    "people",
    "guy",
    "girl",
    "teacher",
    "doctor",
    "neighbour",
    "neighbor",
    "coworker",
    "colleague",
    "roommate",
    "my",
    "your",
    "the",
    "a",
    "an",
    "and",
];

pub struct PeopleInput<'a> {
    pub name: &'a str,
    pub user_name: &'a str,
    /// People she already knows, one per line, so names are kept the same.
    pub known: &'a str,
    pub lines: &'a [TranscriptLine],
    pub tz: chrono_tz::Tz,
}

/// People named in a conversation who are neither her nor the person she
/// talks with. A name the transcript does not contain is dropped, and so
/// are roles without a name, her name and theirs. `by_her` comes from
/// where the name appears, not from the model: a name the other person
/// wrote was told to her.
pub async fn extract_people(
    llm: &ModelHandle,
    prompts: &PromptLibrary,
    input: PeopleInput<'_>,
) -> Result<Vec<PersonDraft>> {
    if input.lines.is_empty() {
        return Ok(Vec::new());
    }
    let known = if input.known.trim().is_empty() {
        "(nobody yet)"
    } else {
        input.known
    };
    let days = input
        .lines
        .last()
        .map(|l| calendar(l.at, input.tz))
        .unwrap_or_default();
    let system = prompts.render(
        "people_extract",
        &[
            ("name", input.name),
            ("user", input.user_name),
            ("known", known),
            ("calendar", &days),
        ],
    );
    let transcript = render_transcript(input.lines, input.tz);
    let value = llm.complete_json(&system, &transcript).await?;
    Ok(check_people(&value, &input))
}

/// The checks of [`extract_people`] on a model answer
/// (`{"people": [{"name", "relation", "note"}]}`).
pub fn check_people(value: &serde_json::Value, input: &PeopleInput<'_>) -> Vec<PersonDraft> {
    use oshi_core::text::{clean_name, fold_words, truncate_chars};
    let raw: Vec<RawPerson> = value
        .get("people")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .unwrap_or_default()
        .unwrap_or_default();
    let line_words = |by_her: bool| -> Vec<Vec<String>> {
        input
            .lines
            .iter()
            .filter(|l| (l.speaker == input.name) == by_her)
            .map(|l| fold_words(&sanitize::for_transcript(&l.text)))
            .collect()
    };
    let (theirs, hers) = (line_words(false), line_words(true));
    let said_in = |name: &[String], lines: &[Vec<String>]| {
        lines.iter().any(|w| name.iter().all(|n| w.contains(n)))
    };
    let (me, them) = (fold_words(input.name), fold_words(input.user_name));
    let mut out: Vec<PersonDraft> = Vec::new();
    for p in raw.into_iter().take(24) {
        let name = clean_name(p.name.trim().trim_matches(['"', '\'', '.', ',']));
        let folded = fold_words(&name);
        let chars = name.chars().count();
        if !(2..=40).contains(&chars)
            || folded.is_empty()
            || folded.len() > 4
            || name.chars().any(|c| c.is_ascii_digit())
            || folded.iter().all(|w| ROLE_WORDS.contains(&w.as_str()))
            || folded == me
            || folded == them
            || out.iter().any(|o| fold_words(&o.name) == folded)
        {
            continue;
        }
        let by_her = if said_in(&folded, &theirs) {
            false
        } else if said_in(&folded, &hers) {
            true
        } else {
            // Not in the conversation: made up.
            continue;
        };
        let note = sanitize::sanitize_item(&p.note)
            .map(|n| truncate_chars(&n.split_whitespace().collect::<Vec<_>>().join(" "), 200))
            .unwrap_or_default();
        let relation = sanitize::sanitize_item(&p.relation)
            .map(|r| truncate_chars(&clean_name(&r), 60))
            .unwrap_or_default();
        out.push(PersonDraft {
            name,
            relation,
            by_her,
            note,
        });
        if out.len() >= MAX_PEOPLE {
            break;
        }
    }
    out
}

/// Output tokens a note of `max_chars` may need, with some slack.
fn note_budget(max_chars: usize) -> u32 {
    (max_chars / 3 + 256).min(8192) as u32
}

async fn complete_text(
    llm: &ModelHandle,
    system: String,
    user: String,
    max_chars: usize,
) -> Result<String> {
    let resp = llm
        .with_min_output_tokens(note_budget(max_chars))
        .complete_plain(vec![ChatMessage::system(system), ChatMessage::user(user)])
        .await?;
    Ok(resp.content.trim().to_string())
}

/// Produces the new short memory note. The caller writes it through
/// [`crate::ShortMemory::write`], which applies the watcher checks.
pub async fn rewrite_short_memory(
    llm: &ModelHandle,
    prompts: &PromptLibrary,
    name: &str,
    current: &str,
    events: &str,
    max_chars: usize,
    today: &str,
) -> Result<String> {
    let max = max_chars.to_string();
    let current = if current.trim().is_empty() {
        "(empty)"
    } else {
        current
    };
    let system = prompts.render(
        "short_memory",
        &[
            ("name", name),
            ("max_chars", &max),
            ("current", current),
            ("events", events),
            ("today", today),
        ],
    );
    complete_text(llm, system, "Write the updated note now.".into(), max_chars).await
}

pub struct ProfileInput<'a> {
    pub name: &'a str,
    pub user_name: &'a str,
    pub current: &'a str,
    pub lines: &'a [TranscriptLine],
    pub tz: chrono_tz::Tz,
    pub max_chars: usize,
}

pub async fn update_profile(
    llm: &ModelHandle,
    prompts: &PromptLibrary,
    input: ProfileInput<'_>,
) -> Result<String> {
    let max = input.max_chars.to_string();
    let transcript = render_transcript(input.lines, input.tz);
    let current = if input.current.trim().is_empty() {
        "(empty)"
    } else {
        input.current
    };
    let days = input
        .lines
        .last()
        .map(|l| calendar(l.at, input.tz))
        .unwrap_or_default();
    let system = prompts.render(
        "user_profile",
        &[
            ("name", input.name),
            ("user", input.user_name),
            ("max_chars", &max),
            ("current", current),
            ("transcript", &transcript),
            ("calendar", &days),
        ],
    );
    complete_text(
        llm,
        system,
        "Write the updated notes now.".into(),
        input.max_chars,
    )
    .await
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionSummary {
    pub topic: String,
    pub summary: String,
}

/// Compacts part of a conversation into a first-person note.
pub async fn summarize(
    llm: &ModelHandle,
    prompts: &PromptLibrary,
    name: &str,
    previous: &str,
    lines: &[TranscriptLine],
    tz: chrono_tz::Tz,
    max_words: usize,
) -> Result<SessionSummary> {
    let max = max_words.to_string();
    let previous = if previous.trim().is_empty() {
        "(none)"
    } else {
        previous
    };
    let system = prompts.render(
        "compaction",
        &[("name", name), ("previous", previous), ("max_words", &max)],
    );
    let value = llm
        .complete_json(&system, &render_transcript(lines, tz))
        .await?;
    let mut s: SessionSummary = serde_json::from_value(value).unwrap_or_default();
    s.summary = sanitize::sanitize_document(&s.summary).unwrap_or_default();
    s.topic = sanitize::clean(&s.topic);
    Ok(s)
}
