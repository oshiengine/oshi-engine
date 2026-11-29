//! Tools the character can use.
//!
//! Engine tools are executed here. Module tools are declared by modules
//! when they connect; calls are forwarded as `tool_invoke` events and the
//! module answers through the API. Every call passes the watcher first.

use std::collections::HashMap;
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use oshi_core::feature;
use oshi_core::tool::{ToolOwner, ToolResult, ToolSpec};
use oshi_core::{Error, Result};
use serde_json::json;
use tokio::sync::oneshot;

pub const RECALL: &str = "recall_memory";
pub const TOPIC_CHANGED: &str = "topic_changed";
pub const SEND_MESSAGE: &str = "send_message";
pub const LEAVE: &str = "leave_conversation";

pub fn builtin() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: RECALL.into(),
            description: "Try to remember something from the past: events, things people told you, plans. Use a short description of what you are trying to remember.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "What you are trying to remember"},
                    "about_this_person": {"type": "boolean", "default": true, "description": "Only memories about the person you are talking with"}
                },
                "required": ["query"]
            }),
            owner: ToolOwner::Engine,
            feature: Some(feature::MEMORY.into()),
        },
        ToolSpec {
            name: TOPIC_CHANGED.into(),
            description: "Use when the conversation clearly moved on to a different subject, so you can put the previous one behind you.".into(),
            parameters: json!({
                "type": "object",
                "properties": {"new_topic": {"type": "string", "description": "A few words naming the new subject"}},
                "required": ["new_topic"]
            }),
            owner: ToolOwner::Engine,
            feature: None,
        },
        ToolSpec {
            name: SEND_MESSAGE.into(),
            description: "Write to the person you are talking with on a different app instead of this chat.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "platform": {"type": "string", "description": "App to write on, e.g. telegram"},
                    "text": {"type": "string", "description": "The message"}
                },
                "required": ["platform", "text"]
            }),
            owner: ToolOwner::Engine,
            feature: None,
        },
        ToolSpec {
            name: LEAVE.into(),
            description: "End the conversation for now because you want or need to go. Say goodbye in your reply as well.".into(),
            parameters: json!({
                "type": "object",
                "properties": {"reason": {"type": "string", "description": "Why you are leaving"}},
                "required": ["reason"]
            }),
            owner: ToolOwner::Engine,
            feature: None,
        },
    ]
}

/// Tools declared by connected modules plus calls waiting for their results.
#[derive(Default)]
pub struct ToolRegistry {
    module_tools: RwLock<HashMap<String, Vec<ToolSpec>>>,
    pending: Mutex<HashMap<String, oneshot::Sender<ToolResult>>>,
}

impl ToolRegistry {
    pub fn set_module_tools(&self, module_id: &str, tools: Vec<ToolSpec>) {
        if let Ok(mut m) = self.module_tools.write() {
            if tools.is_empty() {
                m.remove(module_id);
            } else {
                m.insert(module_id.to_string(), tools);
            }
        }
    }

    pub fn remove_module(&self, module_id: &str) {
        self.set_module_tools(module_id, Vec::new());
    }

    /// Every tool available in a chat, given the user's enabled features.
    pub fn available(&self, enabled: &dyn Fn(&str) -> bool) -> Vec<ToolSpec> {
        let mut out: Vec<ToolSpec> = builtin();
        if let Ok(m) = self.module_tools.read() {
            for tools in m.values() {
                out.extend(tools.iter().cloned());
            }
        }
        out.retain(|t| t.feature.as_deref().is_none_or(enabled));
        out
    }

    /// Registers a call and returns the receiver for its result.
    pub fn expect(&self, call_id: &str) -> oneshot::Receiver<ToolResult> {
        let (tx, rx) = oneshot::channel();
        if let Ok(mut p) = self.pending.lock() {
            p.insert(call_id.to_string(), tx);
        }
        rx
    }

    /// Called by the API when a module posts a result.
    pub fn resolve(&self, result: ToolResult) -> Result<()> {
        let tx = self
            .pending
            .lock()
            .ok()
            .and_then(|mut p| p.remove(&result.call_id))
            .ok_or_else(|| {
                Error::not_found(format!("no pending tool call `{}`", result.call_id))
            })?;
        tx.send(result)
            .map_err(|_| Error::conflict("tool call already timed out"))
    }

    pub fn forget(&self, call_id: &str) {
        if let Ok(mut p) = self.pending.lock() {
            p.remove(call_id);
        }
    }
}

/// Time a module has to answer a tool call.
pub const MODULE_TOOL_TIMEOUT: Duration = Duration::from_secs(30);
