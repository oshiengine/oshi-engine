use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{ChatId, MessageId, UserId};
use crate::platform::{ChatKind, Platform};

/// Who wrote a message from the conversation's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// A human user.
    User,
    /// The character.
    Assistant,
    /// Engine instructions. Never shown to users, never stored as memory.
    System,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::System => "system",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "assistant" => Role::Assistant,
            "system" => Role::System,
            _ => Role::User,
        }
    }
}

/// Where the text of a message came from.
///
/// Memory writers only accept `Platform` and `Character` origins. Anything
/// produced by the engine itself (watcher notes, goodbye cues, tool output)
/// is `Engine` and is filtered out before it can reach memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Platform,
    Character,
    Engine,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Platform => "platform",
            Origin::Character => "character",
            Origin::Engine => "engine",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "character" => Origin::Character,
            "engine" => Origin::Engine,
            _ => Origin::Platform,
        }
    }

    pub fn is_memorable(self) -> bool {
        !matches!(self, Origin::Engine)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Image,
    Audio,
    Video,
    File,
    Sticker,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub kind: AttachmentKind,
    /// File uploaded to the engine with `POST /v1/media`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Short text description, e.g. a caption or an image description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl Attachment {
    pub fn new(kind: AttachmentKind) -> Self {
        Self {
            kind,
            media_id: None,
            url: None,
            mime: None,
            name: None,
            description: None,
        }
    }
}

/// Media stored by the engine, as returned by `POST /v1/media`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaInfo {
    pub id: String,
    pub mime: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Sender as identified by the platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ExternalUser {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// Chat as identified by the platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ExternalChat {
    pub id: String,
    #[serde(default)]
    pub kind: ChatKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// A message a module received from its platform and hands to the engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundMessage {
    pub platform: Platform,
    /// Required from modules. Novel clients leave it out: the engine knows the chat.
    #[serde(default)]
    pub chat: ExternalChat,
    /// Required from modules. Clients signed in as a user leave it out.
    #[serde(default)]
    pub sender: ExternalUser,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Message id on the platform, used for replies and deduplication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_external_id: Option<String>,
    /// When the platform says the message was sent. Defaults to receive time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<DateTime<Utc>>,
    /// Whether the character was explicitly addressed (mention, reply, DM).
    #[serde(default = "default_true")]
    pub addressed: bool,
}

fn default_true() -> bool {
    true
}

/// A message the engine asks a module to deliver.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboundMessage {
    pub id: MessageId,
    pub chat_id: ChatId,
    pub platform: Platform,
    pub external_chat_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_external_id: Option<String>,
    /// Suggested typing delay before the message shows up, in milliseconds.
    #[serde(default)]
    pub typing_ms: u64,
}

/// A message as persisted in the engine log.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: MessageId,
    pub chat_id: ChatId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<UserId>,
    pub role: Role,
    pub origin: Origin,
    pub platform: Platform,
    pub content: String,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
    #[serde(default)]
    pub meta: serde_json::Value,
}

impl StoredMessage {
    pub fn is_memorable(&self) -> bool {
        self.role != Role::System && self.origin.is_memorable()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
    Accepted,
    /// Same platform message id was already stored.
    Duplicate,
    /// Unknown sender, disabled user or feature.
    Ignored,
    /// Unknown sender waiting for owner approval.
    Pending,
}

/// Answer to an inbound message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Receipt {
    pub status: ReceiptStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<UserId>,
    /// Engine text the module may show the sender, e.g. "this chat is private".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// The notice answers something the sender just did (a link code, a
    /// yes to a link question): show it every time.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answer: bool,
}
