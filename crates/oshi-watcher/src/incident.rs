//! Incidents raised by the detectors and the recovery each one calls for.

use std::fmt;

use oshi_core::config::WatcherConfig;
use serde::{Deserialize, Serialize};

use crate::stream::find_template_leak;

/// What went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncidentKind {
    /// The reply repeats itself.
    Loop,
    /// The reply contains garbage characters or script soup.
    Artifact,
    /// Chat template tokens leaked into the reply.
    TemplateLeak,
    /// The reply exceeds `max_reply_chars`.
    TooLong,
    EmptyReply,
    /// A tool call identical to an earlier one.
    DuplicateToolCall,
    /// Repeated identical calls; the working context must be flushed.
    ToolFlush,
    /// Too many tool calls in one turn.
    ToolSpam,
    MalformedToolCall,
    UnknownTool,
    /// Compactions requested too often.
    CompactionSpam,
    /// A memory write was refused.
    MemoryRejected,
    ContextOverflow,
    ProviderError,
    /// An event the model planned did not fit and was dropped.
    EventDropped,
}

impl IncidentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            IncidentKind::Loop => "loop",
            IncidentKind::Artifact => "artifact",
            IncidentKind::TemplateLeak => "template_leak",
            IncidentKind::TooLong => "too_long",
            IncidentKind::EmptyReply => "empty_reply",
            IncidentKind::DuplicateToolCall => "duplicate_tool_call",
            IncidentKind::ToolFlush => "tool_flush",
            IncidentKind::ToolSpam => "tool_spam",
            IncidentKind::MalformedToolCall => "malformed_tool_call",
            IncidentKind::UnknownTool => "unknown_tool",
            IncidentKind::CompactionSpam => "compaction_spam",
            IncidentKind::MemoryRejected => "memory_rejected",
            IncidentKind::ContextOverflow => "context_overflow",
            IncidentKind::ProviderError => "provider_error",
            IncidentKind::EventDropped => "event_dropped",
        }
    }
}

impl fmt::Display for IncidentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A detected problem with a short human-readable detail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Incident {
    pub kind: IncidentKind,
    pub detail: String,
}

impl Incident {
    pub fn new(kind: IncidentKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for Incident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.detail)
    }
}

/// What the runtime should do about an incident.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Recovery {
    /// Keep going; the guard's message already tells the model what to do.
    Continue,
    /// Keep the reply up to byte offset `at` and drop the rest.
    Truncate { at: usize },
    /// Generate the reply again, shifting the temperature and adding `note`
    /// as a system message.
    Retry {
        temperature_delta: f32,
        note: String,
    },
    /// Drop the working context (tool results, retries), keep the system
    /// prompt and the user's message, then retry with `note`.
    FlushAndRetry { note: String },
    /// Give up on this turn.
    Abort { reason: String },
}

const LOOP_NOTE: &str = "System note: your last reply started repeating itself. Write a fresh reply in your own words, say each thing once, and stop when you are done.";
const ARTIFACT_NOTE: &str =
    "System note: your last reply came out garbled. Reply again in plain, normal sentences.";
const EMPTY_NOTE: &str = "System note: your last reply was empty. Reply to the message.";
const TOOL_SPAM_NOTE: &str = "System note: you have used too many tools this turn. Reply to the person now without calling any more tools.";
const FLUSH_NOTE: &str = "System note: the previous attempt went wrong and was discarded. Answer the latest message directly and simply.";

/// Recovery plan for an incident.
///
/// `attempt` counts recoveries already made in this turn (0 on the first
/// incident). Past `max_retries` the turn is aborted. Loops and artifacts
/// first retry cooler, then flush the working context, since a shorter
/// context often stops a local model from degrading. `Truncate` carries
/// `at: 0` here because the text is unknown; use [`plan_recovery`] to get
/// the real cut point.
pub fn recovery_for(kind: IncidentKind, attempt: u32, max_retries: u32) -> Recovery {
    use IncidentKind as K;
    let abort = |what: &str| Recovery::Abort {
        reason: format!("{what} persisted after {attempt} recovery attempts"),
    };
    match kind {
        K::TemplateLeak | K::TooLong => Recovery::Truncate { at: 0 },
        K::DuplicateToolCall
        | K::MalformedToolCall
        | K::UnknownTool
        | K::MemoryRejected
        | K::CompactionSpam
        | K::EventDropped => Recovery::Continue,
        _ if attempt > max_retries => abort(kind.as_str()),
        K::Loop if attempt == 0 => Recovery::Retry {
            temperature_delta: -0.2,
            note: LOOP_NOTE.into(),
        },
        K::Loop => Recovery::FlushAndRetry {
            note: LOOP_NOTE.into(),
        },
        K::Artifact if attempt == 0 => Recovery::Retry {
            temperature_delta: -0.3,
            note: ARTIFACT_NOTE.into(),
        },
        K::Artifact => Recovery::FlushAndRetry {
            note: ARTIFACT_NOTE.into(),
        },
        K::EmptyReply => Recovery::Retry {
            temperature_delta: 0.1,
            note: EMPTY_NOTE.into(),
        },
        K::ToolSpam => Recovery::Retry {
            temperature_delta: 0.0,
            note: TOOL_SPAM_NOTE.into(),
        },
        K::ToolFlush | K::ContextOverflow => Recovery::FlushAndRetry {
            note: FLUSH_NOTE.into(),
        },
        K::ProviderError => Recovery::Retry {
            temperature_delta: 0.0,
            note: String::new(),
        },
    }
}

/// Like [`recovery_for`], with the truncation point computed from `text`:
/// the leaked token for `TemplateLeak`, the last sentence end within
/// `max_reply_chars` for `TooLong`.
pub fn plan_recovery(
    kind: IncidentKind,
    text: &str,
    attempt: u32,
    cfg: &WatcherConfig,
) -> Recovery {
    match recovery_for(kind, attempt, cfg.max_retries) {
        Recovery::Truncate { .. } => {
            let at = match kind {
                IncidentKind::TemplateLeak => find_template_leak(text).unwrap_or(text.len()),
                _ => truncation_point(text, cfg.max_reply_chars),
            };
            Recovery::Truncate { at }
        }
        other => other,
    }
}

/// Byte offset to cut `text` to at most `max_chars` characters, preferring
/// the end of a sentence in the second half of the allowed length.
pub fn truncation_point(text: &str, max_chars: usize) -> usize {
    let limit = text
        .char_indices()
        .nth(max_chars)
        .map(|(i, _)| i)
        .unwrap_or(text.len());
    if limit >= text.len() {
        return text.len();
    }
    let head = &text[..limit];
    let min = text
        .char_indices()
        .nth(max_chars / 2)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let sentence_end = head
        .char_indices()
        .rev()
        .find(|(i, c)| *i >= min && matches!(c, '.' | '!' | '?' | '\n' | '。' | '！' | '？' | '…'))
        .map(|(i, c)| i + c.len_utf8());
    sentence_end.unwrap_or(limit)
}
