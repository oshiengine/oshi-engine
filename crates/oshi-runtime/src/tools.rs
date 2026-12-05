//! Tools the character can use.
//!
//! Engine tools are executed here. Module tools are declared by modules
//! when they connect; calls are forwarded as `tool_invoke` events and the
//! module answers through the API. Every call passes the watcher first.

use std::collections::HashMap;
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use oshi_core::feature;
use oshi_core::platform::Platform;
use oshi_core::text::truncate_chars;
use oshi_core::tool::{ToolOwner, ToolResult, ToolSpec};
use oshi_core::{Error, Result};
use oshi_store::AlbumEntry;
use oshi_store::chats::Chat;
use serde_json::json;
use tokio::sync::oneshot;

pub const RECALL: &str = "recall_memory";
pub const TOPIC_CHANGED: &str = "topic_changed";
pub const SEND_MESSAGE: &str = "send_message";
pub const LEAVE: &str = "leave_conversation";
pub const SEND_STICKER: &str = "send_sticker";
pub const SEND_PHOTO: &str = "send_photo";
/// Novel mode: go somewhere else together.
pub const GO_TO: &str = "go_to";
/// Novel mode: a Live2D motion or expression.
pub const ACT: &str = "act";
/// Sticker emoji offered in the tool at most; long lists confuse small models.
pub const MAX_STICKERS_IN_TOOL: usize = 50;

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
                    "text": {"type": "string", "description": "The message"},
                    "to": {"type": "string", "description": "Leave it out: it goes to the person you are talking with"}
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
        crate::Engine::look_up_tool(),
    ]
}

/// `send_sticker` with the emoji the platform's module can send.
pub fn sticker_tool(emoji: &[String]) -> ToolSpec {
    let list: Vec<&String> = emoji.iter().take(MAX_STICKERS_IN_TOOL).collect();
    ToolSpec {
        name: SEND_STICKER.into(),
        description: "Send a sticker along with your message, picked by its emoji. When someone asks you for a sticker, call this; otherwise use it now and then, at most one per message. Only this sends a sticker.".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "emoji": {"type": "string", "enum": list, "description": "Emoji of the sticker"}
            },
            "required": ["emoji"]
        }),
        owner: ToolOwner::Engine,
        feature: Some(feature::ATTACHMENTS.into()),
    }
}

/// `send_photo` listing the photos in her album.
pub fn photo_tool(album: &[AlbumEntry]) -> ToolSpec {
    let mut entries: Vec<&AlbumEntry> = album.iter().collect();
    entries.sort_by_key(|e| std::cmp::Reverse(e.id));
    entries.truncate(crate::media::MAX_ALBUM_IN_TOOL);
    let ids: Vec<String> = entries.iter().map(|e| e.id.to_string()).collect();
    let list = entries
        .iter()
        .map(|e| {
            let tags = if e.tags.is_empty() {
                String::new()
            } else {
                format!(" ({})", e.tags.join(", "))
            };
            format!(
                "{}: {}{tags}",
                e.id,
                truncate_chars(e.description.trim(), 160)
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    ToolSpec {
        name: SEND_PHOTO.into(),
        description: format!(
            "Send one of your own photos with your message, when they ask for one or it fits what you are talking about. Only this sends a photo. Your photos: {list}."
        ),
        parameters: json!({
            "type": "object",
            "properties": {
                "photo": {"type": "string", "enum": ids, "description": "Number of the photo"}
            },
            "required": ["photo"]
        }),
        owner: ToolOwner::Engine,
        feature: Some(feature::ATTACHMENTS.into()),
    }
}

/// Sticker and photo tools for a chat on `platform`: offered when the
/// platform's module can deliver them, the user has `attachments` on and,
/// for photos, her album is not empty.
pub(crate) async fn media_tools(
    engine: &crate::Engine,
    platform: &Platform,
    enabled: &(dyn Fn(&str) -> bool + Sync),
) -> Vec<ToolSpec> {
    if !enabled(feature::ATTACHMENTS) {
        return Vec::new();
    }
    let caps = engine.platform_caps(platform);
    let mut out = Vec::new();
    if caps.can_send_stickers() {
        out.push(sticker_tool(&caps.stickers));
    }
    if caps.can_send_photos() {
        match engine.album().await {
            Ok(album) if !album.is_empty() => out.push(photo_tool(&album)),
            Ok(_) => {}
            Err(e) => tracing::debug!(error = %e, "could not read the album"),
        }
    }
    out
}

/// Novel chats while she is with the user: `go_to`, and `act` when the
/// user has `avatar` on and an avatar is active. Elsewhere none.
pub(crate) async fn novel_tools(
    engine: &crate::Engine,
    chat: &Chat,
    enabled: &(dyn Fn(&str) -> bool + Sync),
) -> Vec<ToolSpec> {
    if !crate::novel::is_novel(&chat.platform) || !enabled(feature::NOVEL) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(t) = engine.go_to_tool(chat).await {
        out.push(t);
    }
    let present = match chat.user_id {
        Some(u) => engine.colocated(u).await.unwrap_or(false),
        None => false,
    };
    if present
        && enabled(feature::AVATAR)
        && let Some(t) = engine.act_tool()
    {
        out.push(t);
    }
    out
}

/// Every tool she has in a chat with `user`, given their features.
pub(crate) async fn for_chat(
    engine: &crate::Engine,
    chat: &Chat,
    user: Option<&oshi_core::user::User>,
    enabled: &(dyn Fn(&str) -> bool + Sync),
) -> Vec<ToolSpec> {
    let mut tools = engine.inner.tools.available(enabled);
    if crate::novel::is_novel(&chat.platform) {
        // Face to face there is no other app to write on.
        tools.retain(|t| t.name != SEND_MESSAGE);
    }
    tools.extend(media_tools(engine, &chat.platform, enabled).await);
    tools.extend(novel_tools(engine, chat, enabled).await);
    if enabled(feature::TRAVEL) {
        let who = crate::contacts::Asker::in_chat(user, chat.kind);
        tools.push(engine.travel_tool(&who).await);
    }
    tools.extend(engine.activity_tools(chat, enabled));
    // Their answer to an invite of hers, in a private chat with them.
    if chat.kind == oshi_core::platform::ChatKind::Private
        && let Some(uid) = chat.user_id
        && let Ok(Some(u)) = engine
            .inner
            .db
            .call(move |c| oshi_store::users::get(c, &uid))
            .await
        && let Some(t) = engine.answer_invite_tool(&u)
    {
        tools.push(t);
    }
    // Where the person she talks with is going; one person per chat. Not
    // on a phone app while they stand in front of her; said in person, it
    // counts.
    if chat.kind == oshi_core::platform::ChatKind::Private
        && enabled(feature::MEMORY)
        && let Some(uid) = chat.user_id
        && (crate::novel::is_novel(&chat.platform) || !engine.in_front(uid).await)
    {
        tools.push(crate::whereabouts::whereabouts_tool());
    }
    tools
}

impl crate::Engine {
    /// The tools she would be offered in a chat right now.
    pub async fn tools_for_chat(
        &self,
        chat: oshi_core::ids::ChatId,
    ) -> oshi_core::Result<Vec<ToolSpec>> {
        let c = crate::turn::load_chat(self, chat).await?;
        let user = match c.user_id {
            Some(id) => {
                self.inner
                    .db
                    .call(move |db| oshi_store::users::get(db, &id))
                    .await?
            }
            None => None,
        };
        let enabled = |f: &str| user.as_ref().is_some_and(|u| self.feature_enabled(u, f));
        Ok(for_chat(self, &c, user.as_ref(), &enabled).await)
    }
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
