//! Per-session tool call guard: fixes calls, blocks identical repeats and
//! caps the number of calls per turn.

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use oshi_core::config::WatcherConfig;
use oshi_core::rng::stable_hash;
use oshi_core::tool::{ToolCall, ToolSpec};
use oshi_llm::types::RawToolCall;
use serde_json::Value;

use crate::fixer::{Correction, FixError, backticked, correction_notice, fix_inner};
use crate::incident::{Incident, IncidentKind};

/// Fingerprints older than this are forgotten at the start of a turn.
const FINGERPRINT_TTL_MINUTES: i64 = 15;

/// What to do with one tool call.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolVerdict {
    /// Execute the call. `notice` explains any fixes to the model.
    Run {
        call: ToolCall,
        corrections: Vec<Correction>,
        notice: Option<String>,
    },
    /// The call cannot run; send `message` back as the tool result.
    Reject { message: String, incident: Incident },
    /// The exact same call was already made; send `message` back instead
    /// of running it.
    Duplicate {
        call: ToolCall,
        attempt: u32,
        message: String,
        incident: Incident,
    },
    /// The same call keeps coming back. Flush the working context and
    /// retry the turn.
    Flush {
        call: ToolCall,
        attempt: u32,
        message: String,
        incident: Incident,
    },
    /// Too many calls this turn; the model must answer without tools.
    Limit { message: String, incident: Incident },
}

#[derive(Debug, Clone)]
struct Seen {
    attempts: u32,
    last: DateTime<Utc>,
}

/// Tool call guard for one chat session.
#[derive(Debug, Clone)]
pub struct ToolGuard {
    cfg: WatcherConfig,
    calls_this_turn: u32,
    seen: HashMap<u64, Seen>,
}

impl ToolGuard {
    pub fn new(cfg: &WatcherConfig) -> Self {
        Self {
            cfg: cfg.clone(),
            calls_this_turn: 0,
            seen: HashMap::new(),
        }
    }

    /// Replaces the config and keeps the call history.
    pub fn set_config(&mut self, cfg: &WatcherConfig) {
        self.cfg = cfg.clone();
    }

    /// Resets the per-turn call count and forgets old fingerprints.
    pub fn begin_turn(&mut self, now: DateTime<Utc>) {
        self.calls_this_turn = 0;
        let cutoff = now - Duration::minutes(FINGERPRINT_TTL_MINUTES);
        self.seen.retain(|_, s| s.last >= cutoff);
    }

    /// Forgets every fingerprint, e.g. after the runtime flushed the context.
    pub fn reset(&mut self) {
        self.seen.clear();
    }

    /// Forgets one call so it may run again.
    pub fn forget(&mut self, call: &ToolCall) {
        self.seen.remove(&fingerprint(call));
    }

    /// Calls inspected since the last [`begin_turn`](Self::begin_turn).
    pub fn calls_this_turn(&self) -> u32 {
        self.calls_this_turn
    }

    /// Decides what to do with a call from the model.
    pub fn inspect(
        &mut self,
        raw: &RawToolCall,
        specs: &[ToolSpec],
        now: DateTime<Utc>,
    ) -> ToolVerdict {
        self.calls_this_turn += 1;
        let enabled = self.cfg.enabled;
        let max = self.cfg.max_tool_calls_per_turn;
        if enabled && max > 0 && self.calls_this_turn > max {
            return ToolVerdict::Limit {
                message: format!(
                    "You already made {max} tool calls this turn, which is the limit. Stop calling tools and reply to the person now with what you have."
                ),
                incident: Incident::new(
                    IncidentKind::ToolSpam,
                    format!(
                        "{} tool calls in one turn, limit {max}",
                        self.calls_this_turn
                    ),
                ),
            };
        }

        let fixed = match fix_inner(raw, specs, &self.cfg) {
            Ok((fixed, missing)) if missing.is_empty() || !enabled => fixed,
            Ok((fixed, missing)) => {
                let err = FixError::MissingRequired {
                    tool: fixed.call.name,
                    fields: missing,
                };
                return reject(&err, specs);
            }
            Err(err) => return reject(&err, specs),
        };
        let notice =
            Some(correction_notice(&fixed.call.name, &fixed.corrections)).filter(|n| !n.is_empty());
        if !enabled {
            return ToolVerdict::Run {
                call: fixed.call,
                corrections: fixed.corrections,
                notice,
            };
        }

        let fp = fingerprint(&fixed.call);
        let entry = self.seen.entry(fp).or_insert(Seen {
            attempts: 0,
            last: now,
        });
        entry.attempts += 1;
        entry.last = now;
        let attempt = entry.attempts;
        let flush_at = self.cfg.identical_call_flush_at.max(2);
        let name = fixed.call.name.clone();

        if attempt == 1 {
            return ToolVerdict::Run {
                call: fixed.call,
                corrections: fixed.corrections,
                notice,
            };
        }
        if attempt >= flush_at {
            // After the flush the earlier result is gone, so the call may run again.
            entry.attempts = 0;
            return ToolVerdict::Flush {
                call: fixed.call,
                attempt,
                message: format!(
                    "You made the exact same `{name}` call {attempt} times. The working context is being reset so you can start this turn fresh."
                ),
                incident: Incident::new(
                    IncidentKind::ToolFlush,
                    format!("identical `{name}` call repeated {attempt} times"),
                ),
            };
        }
        ToolVerdict::Duplicate {
            call: fixed.call,
            attempt,
            message: format!(
                "You already made this exact call to `{name}` with the same arguments, and its result is above. Repeating it will not give a different answer, so something is wrong. Use the result you have, try different arguments, or reply to the person."
            ),
            incident: Incident::new(
                IncidentKind::DuplicateToolCall,
                format!("identical `{name}` call, attempt {attempt}"),
            ),
        }
    }
}

fn reject(err: &FixError, specs: &[ToolSpec]) -> ToolVerdict {
    let names: Vec<String> = specs.iter().map(|s| s.name.clone()).collect();
    let (kind, message) = match err {
        FixError::UnknownTool { name, suggestions } => {
            let mut m = if name.trim().is_empty() {
                "Your tool call had no readable tool name.".to_string()
            } else {
                format!("There is no tool named `{name}`.")
            };
            if !suggestions.is_empty() {
                m.push_str(&format!(
                    " Did you mean {}?",
                    backticked(suggestions, " or ")
                ));
            }
            if names.is_empty() {
                m.push_str(" No tools are available right now, so reply without them.");
            } else {
                m.push_str(&format!(" Available tools: {}.", backticked(&names, ", ")));
            }
            (IncidentKind::UnknownTool, m)
        }
        FixError::MissingRequired { tool, fields } => (
            IncidentKind::MalformedToolCall,
            format!(
                "Your call to `{tool}` is missing the required argument{} {}. Call it again with all required arguments.",
                if fields.len() == 1 { "" } else { "s" },
                backticked(fields, ", ")
            ),
        ),
        FixError::Unparseable { tool, detail } => (
            IncidentKind::MalformedToolCall,
            format!(
                "Your call to `{tool}` could not be read ({detail}). Send the arguments as one JSON object."
            ),
        ),
    };
    ToolVerdict::Reject {
        message,
        incident: Incident::new(kind, err.to_string()),
    }
}

/// Hash of the tool name and its arguments as canonical JSON (sorted keys).
pub fn fingerprint(call: &ToolCall) -> u64 {
    let mut canon = String::new();
    canonical_json(&call.arguments, &mut canon);
    stable_hash(&[call.name.as_bytes(), canon.as_bytes()])
}

fn canonical_json(v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String((*k).clone()).to_string());
                out.push(':');
                if let Some(val) = m.get(k.as_str()) {
                    canonical_json(val, out);
                }
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical_json(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}
