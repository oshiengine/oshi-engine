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
    let system = prompts.render(
        "memory_extract",
        &[
            ("name", input.name),
            ("user", input.user_name),
            ("known", known),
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
    let mut out = Vec::new();
    for m in items.into_iter().take(12) {
        if m.content.trim().is_empty() {
            continue;
        }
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
            user_id: if m.about_user.unwrap_or(true) {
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
    Ok(out)
}

async fn complete_text(llm: &ModelHandle, system: String, user: String) -> Result<String> {
    let resp = llm
        .complete(
            vec![ChatMessage::system(system), ChatMessage::user(user)],
            &[],
        )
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
        ],
    );
    complete_text(llm, system, "Write the updated note now.".into()).await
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
    let system = prompts.render(
        "user_profile",
        &[
            ("name", input.name),
            ("user", input.user_name),
            ("max_chars", &max),
            ("current", current),
            ("transcript", &transcript),
        ],
    );
    complete_text(llm, system, "Write the updated notes now.".into()).await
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
