//! Prompt assembly.
//!
//! One system message, built from sections in a fixed order (model profile
//! prompt is added later by the model handle):
//!
//! 1. engine rules (`core.md`)
//! 2. personality (owner-written)
//! 3. right now: time, place, activity (life simulation)
//!    and in novel chats: where you are, the scene
//! 4. how she feels (emotion)
//! 5. recent days (short memory)
//! 6. the person she is talking with (profile + relationship)
//! 7. earlier in this conversation (compaction summary)
//! 8. recalled memories
//! 9. elsewhere: the same person on other apps in the last hours
//! 10. their plans: the person's calendar, in private chats
//! 11. her positions (stance ledger)
//! 12. learned tool-call reminders (watcher)
//! 13. the situation: activation, returning, goodbye, initiative, flush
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
    /// Novel mode: the scene she shares with the user.
    pub place: String,
    pub emotion_block: String,
    pub short_memory: String,
    pub profile: String,
    pub summary: &'a str,
    pub recalled: String,
    pub elsewhere: String,
    /// What is in the person's calendar (private chats only).
    pub plans: String,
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

/// When something happened, as she would say it: "a moment ago", "20
/// minutes ago", "at 15:20", "yesterday at 21:10", "on Sun 20:14".
pub(crate) fn seen_at(t: DateTime<Utc>, now: DateTime<Utc>, tz: chrono_tz::Tz) -> String {
    let ago = now - t;
    if ago < Duration::minutes(2) {
        return "a moment ago".into();
    }
    if ago < Duration::minutes(60) {
        return format!("{} minutes ago", ago.num_minutes());
    }
    let (day, today) = (
        t.with_timezone(&tz).date_naive(),
        now.with_timezone(&tz).date_naive(),
    );
    let clock = t.with_timezone(&tz).format("%H:%M");
    if day == today {
        format!("at {clock}")
    } else if day.succ_opt() == Some(today) {
        format!("yesterday at {clock}")
    } else {
        format!("on {}", when(t, now, tz))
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
    // She watched them type it, standing in front of her.
    let seen = if m.meta.get("in_front").and_then(|v| v.as_bool()) == Some(true) {
        " · typed right in front of you"
    } else {
        ""
    };
    format!(
        "[{} · {}{seen}] {speaker}{}",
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
    section(&mut system, "Where you are", &input.place);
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
        let name = oshi_core::text::clean_name(&u.display_name);
        section(&mut system, &format!("About {name}"), &about);
    }
    section(&mut system, "Earlier in this conversation", input.summary);
    section(&mut system, "Memories", &input.recalled);
    section(&mut system, "Elsewhere", &input.elsewhere);
    if let Some(u) = input.user {
        section(
            &mut system,
            &format!("{}'s plans", oshi_core::text::clean_name(&u.display_name)),
            &input.plans,
        );
    }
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

/// Removes the `[platform · time]` or bare `[platform]` tag a model may
/// imitate at the start of a line.
pub(crate) fn strip_echoed_tag(text: &str) -> String {
    let strip = |line: &str| -> String {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix('[')
            && let Some(end) = rest.find(']')
        {
            let tag = &rest[..end];
            let platform_like = !tag.is_empty()
                && tag.len() <= 24
                && tag
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
            if tag.contains('·') || platform_like {
                return rest[end + 1..].trim_start().to_string();
            }
        }
        line.to_string()
    };
    text.trim_start()
        .lines()
        .map(strip)
        .collect::<Vec<_>>()
        .join("\n")
}

/// English name of the language the other side writes in, from their last
/// few messages. A guess that whatlang is unsure about only counts when it
/// matches `locale`, the person's language setting. `None` when unsure.
pub(crate) fn chat_language(
    context: &[StoredMessage],
    locale: Option<&str>,
) -> Option<&'static str> {
    let hint = locale.and_then(locale_language);
    let theirs: Vec<&str> = context
        .iter()
        .rev()
        .filter(|m| m.role == Role::User && m.is_memorable())
        .map(|m| m.content.as_str())
        .collect();
    // Short chat lines often fail; a wider window usually settles it.
    let detector = whatlang::Detector::with_denylist(RARE_LANGUAGES.to_vec());
    for n in [6, 20] {
        let text = theirs[..n.min(theirs.len())].join("\n");
        if text.chars().filter(|c| c.is_alphabetic()).count() < 20 {
            continue;
        }
        if let Some(info) = detector.detect(&text) {
            let name = info.lang().eng_name();
            if info.is_reliable() || (hint == Some(name) && info.confidence() >= HINTED_CONFIDENCE)
            {
                return Some(name);
            }
        }
    }
    None
}

/// Enough for a guess that agrees with the person's language setting.
const HINTED_CONFIDENCE: f64 = 0.2;
/// Nobody chats in these, but informal English gets mistaken for them.
const RARE_LANGUAGES: &[whatlang::Lang] = &[whatlang::Lang::Lat, whatlang::Lang::Epo];

/// whatlang's English name for the language of a BCP 47 tag like `pt-BR`.
fn locale_language(tag: &str) -> Option<&'static str> {
    let primary = tag.split(['-', '_']).next()?.to_ascii_lowercase();
    let code = match primary.as_str() {
        "en" => "eng",
        "it" => "ita",
        "es" => "spa",
        "fr" => "fra",
        "de" => "deu",
        "pt" => "por",
        "nl" => "nld",
        "pl" => "pol",
        "ru" => "rus",
        "uk" => "ukr",
        "cs" => "ces",
        "sv" => "swe",
        "da" => "dan",
        "nb" | "no" => "nob",
        "fi" => "fin",
        "hu" => "hun",
        "ro" => "ron",
        "el" => "ell",
        "tr" => "tur",
        "ar" => "ara",
        "he" => "heb",
        "ja" => "jpn",
        "zh" => "cmn",
        "ko" => "kor",
        _ => return None,
    };
    whatlang::Lang::from_code(code).map(|l| l.eng_name())
}
