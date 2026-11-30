//! Prompt assembly.
//!
//! One system message, built from sections in a fixed order (model profile
//! prompt is added later by the model handle):
//!
//! 1. engine rules (`core.md`)
//! 2. personality (owner-written)
//! 3. right now: time, place, activity (life simulation)
//! 4. how she feels (emotion)
//! 5. recent days (short memory)
//! 6. the person she is talking with (profile + relationship)
//! 7. earlier in this conversation (compaction summary)
//! 8. recalled memories
//! 9. elsewhere: the same person on other apps in the last hours
//! 10. her positions (stance ledger)
//! 11. learned tool-call reminders (watcher)
//! 12. the situation: activation, returning, goodbye, initiative, flush
//!
//! Then the conversation: user messages tagged with app and local time,
//! her own messages untagged.

use chrono::{DateTime, Duration, Utc};
use oshi_core::emotion::Relationship;
use oshi_core::message::{Role, StoredMessage};
use oshi_core::platform::ChatKind;
use oshi_core::user::User;
use oshi_llm::ChatMessage;
use oshi_store::chats::Chat;

pub(crate) struct PromptInput<'a> {
    pub personality: &'a str,
    pub chat: &'a Chat,
    pub user: Option<&'a User>,
    pub relationship: Option<&'a Relationship>,
    pub now_block: String,
    pub emotion_block: String,
    pub short_memory: String,
    pub profile: String,
    pub summary: &'a str,
    pub recalled: String,
    pub elsewhere: String,
    pub stance: String,
    pub reminders: Vec<String>,
    pub situation: String,
    pub context: &'a [StoredMessage],
    pub tz: chrono_tz::Tz,
    pub now: DateTime<Utc>,
}

fn section(out: &mut String, title: &str, body: &str) {
    let body = body.trim();
    if body.is_empty() {
        return;
    }
    out.push_str("\n\n## ");
    out.push_str(title);
    out.push('\n');
    out.push_str(body);
}

pub(crate) fn describe_relationship(r: &Relationship) -> String {
    let affection = match r.affection {
        a if a < 0.15 => "You do not feel much for them.",
        a if a < 0.35 => "You are friendly with them, not close.",
        a if a < 0.6 => "You are fond of them.",
        a if a < 0.8 => "You feel close to them.",
        _ => "You are deeply attached to them.",
    };
    let trust = match r.trust {
        t if t < 0.2 => "You do not really trust them.",
        t if t < 0.5 => "You trust them a little.",
        t if t < 0.8 => "You trust them.",
        _ => "You trust them completely.",
    };
    let mut s = format!("{affection} {trust}");
    if r.familiarity < 0.05 {
        s.push_str(" You have only just started talking.");
    }
    if r.irritation > 0.5 {
        s.push_str(" You are annoyed with them right now.");
    } else if r.irritation > 0.25 {
        s.push_str(" They got on your nerves a bit recently.");
    }
    s
}

/// `Sun 20:14`, or `12 Nov 20:14` for messages older than six days.
pub(crate) fn when(t: DateTime<Utc>, now: DateTime<Utc>, tz: chrono_tz::Tz) -> String {
    let local = t.with_timezone(&tz);
    if now - t > Duration::days(6) {
        local.format("%-d %b %H:%M").to_string()
    } else {
        local.format("%a %H:%M").to_string()
    }
}

pub(crate) fn tag_user_message(
    m: &StoredMessage,
    chat: &Chat,
    now: DateTime<Utc>,
    tz: chrono_tz::Tz,
) -> String {
    let speaker = if chat.kind != ChatKind::Private {
        m.meta
            .get("sender")
            .and_then(|v| v.as_str())
            .map(|s| format!("{s}: "))
            .unwrap_or_default()
    } else {
        String::new()
    };
    format!(
        "[{} · {}] {speaker}{}",
        m.platform,
        when(m.created_at, now, tz),
        m.content
    )
}

/// Human friendly length of a pause, e.g. "3 hours".
pub(crate) fn human_gap(d: Duration) -> String {
    let m = d.num_minutes();
    if m < 2 {
        "a moment".into()
    } else if m < 60 {
        format!("{m} minutes")
    } else if m < 60 * 36 {
        let h = (m as f64 / 60.0).round() as i64;
        if h == 1 {
            "an hour".into()
        } else {
            format!("{h} hours")
        }
    } else {
        let days = (m as f64 / 1440.0).round() as i64;
        format!("{days} days")
    }
}

pub(crate) fn build(input: PromptInput<'_>, core: String) -> Vec<ChatMessage> {
    let mut system = core;
    section(&mut system, "Who you are", input.personality);
    section(&mut system, "Right now", &input.now_block);
    section(&mut system, "How you feel", &input.emotion_block);
    section(&mut system, "Your recent days", &input.short_memory);
    if let Some(u) = input.user {
        let mut about = input.profile.trim().to_string();
        if let Some(r) = input.relationship {
            if !about.is_empty() {
                about.push_str("\n\n");
            }
            about.push_str(&describe_relationship(r));
        }
        section(&mut system, &format!("About {}", u.display_name), &about);
    }
    section(&mut system, "Earlier in this conversation", input.summary);
    section(&mut system, "Memories", &input.recalled);
    section(&mut system, "Elsewhere", &input.elsewhere);
    section(&mut system, "Your positions", &input.stance);
    if !input.reminders.is_empty() {
        section(&mut system, "Tool use", &input.reminders.join("\n"));
    }
    section(&mut system, "Now", &input.situation);

    let mut messages = vec![ChatMessage::system(system)];
    for m in input.context {
        match m.role {
            Role::System => continue,
            Role::User => {
                let text = tag_user_message(m, input.chat, input.now, input.tz);
                match messages.last_mut() {
                    Some(last) if last.role == oshi_llm::ChatRole::User => {
                        last.content.push('\n');
                        last.content.push_str(&text);
                    }
                    _ => messages.push(ChatMessage::user(text)),
                }
            }
            Role::Assistant => match messages.last_mut() {
                Some(last) if last.role == oshi_llm::ChatRole::Assistant => {
                    last.content.push('\n');
                    last.content.push_str(&m.content);
                }
                Some(last) if last.role == oshi_llm::ChatRole::System => {
                    // Templates that need a user turn first get a neutral opener.
                    messages.push(ChatMessage::user("[the chat history continues]"));
                    messages.push(ChatMessage::assistant(m.content.clone()));
                }
                _ => messages.push(ChatMessage::assistant(m.content.clone())),
            },
        }
    }
    if messages
        .last()
        .is_none_or(|m| m.role != oshi_llm::ChatRole::User)
    {
        messages.push(ChatMessage::user(format!(
            "[{} · {}] (no new messages; write your message now)",
            input.chat.platform,
            when(input.now, input.now, input.tz)
        )));
    }
    messages
}

/// Removes a leading `[platform · time]` tag the model may imitate.
pub(crate) fn strip_echoed_tag(text: &str) -> String {
    let t = text.trim_start();
    if let Some(rest) = t.strip_prefix('[')
        && let Some(end) = rest.find(']')
        && rest[..end].contains('·')
    {
        return rest[end + 1..].trim_start().to_string();
    }
    t.to_string()
}

/// English name of the language the other side writes in, from their last
/// few messages. `None` when the text is too short to tell.
pub(crate) fn chat_language(context: &[StoredMessage]) -> Option<&'static str> {
    let text: Vec<&str> = context
        .iter()
        .rev()
        .filter(|m| m.role == Role::User)
        .take(6)
        .map(|m| m.content.as_str())
        .collect();
    let text = text.join("\n");
    if text.chars().filter(|c| c.is_alphabetic()).count() < 20 {
        return None;
    }
    let info = whatlang::detect(&text)?;
    (info.confidence() >= LANGUAGE_CONFIDENCE).then(|| info.lang().eng_name())
}

/// Below this whatlang often names the wrong language for chat text.
const LANGUAGE_CONFIDENCE: f64 = 0.25;
