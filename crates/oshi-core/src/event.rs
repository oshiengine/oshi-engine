//! Events the engine pushes to modules and UIs over the event stream.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::emotion::EmotionState;
use crate::ids::{ActivityId, ChatId, ContactId, UserId};
use crate::message::OutboundMessage;
use crate::platform::Platform;
use crate::presence::PlatformState;

/// Who is allowed to receive an event. The API filters by key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Audience {
    /// Any subscriber with `events:subscribe`.
    All,
    /// Modules serving this platform, admins, and the user bound to the chat.
    Platform(Platform),
    /// One module only (tool invocations, settings changes).
    Module(String),
    /// One user's clients, plus admins.
    User(UserId),
    /// Admin and owner keys only.
    Admin,
}

/// Novel mode: a trip between two scenes that takes time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TripView {
    /// Scene ids and names.
    pub from: String,
    pub from_name: String,
    pub to: String,
    pub to_name: String,
    /// `walk`, `bike`, `motorbike`, `car`, `transit` or `taxi`.
    pub mode: String,
    pub depart_at: DateTime<Utc>,
    pub arrive_at: DateTime<Utc>,
    /// She goes too.
    pub together: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EngineEvent {
    /// Deliver a message on a platform.
    MessageOutbound {
        message: OutboundMessage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user_id: Option<UserId>,
    },
    /// Show or hide the typing indicator.
    Typing {
        platform: Platform,
        external_chat_id: String,
        active: bool,
    },
    /// The character went online or offline on a platform.
    Presence {
        platform: Platform,
        online: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<DateTime<Utc>>,
        /// What she is doing, e.g. "at work". Shown as a status by modules that support it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activity: Option<String>,
    },
    EmotionChanged {
        state: EmotionState,
    },
    /// Novel mode: what the user sees changed. Sent to that user when they
    /// move, when she moves, and when the background switches to night.
    SceneChanged {
        chat_id: ChatId,
        /// Scene id where the user is.
        location: String,
        /// Media id of the background in use (the night one at night).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        background: Option<String>,
        /// Whether the character is in the same virtual space as the user.
        character_present: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scene_name: Option<String>,
        /// Signed URL of `background`, usable in `<img>` and CSS.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        background_url: Option<String>,
        /// The night background is in use.
        #[serde(default)]
        night: bool,
        /// Scene id where she is; `None` while she is away from the shared world.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        her_location: Option<String>,
        /// What she is doing, e.g. "free time".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activity: Option<String>,
        #[serde(default)]
        asleep: bool,
        /// `user_moved`, `she_moved`, `together`, `arrived`, `scene_edited`,
        /// `time` or `sync`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// The user is on the way to `location` and not there yet.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trip: Option<TripView>,
    },
    /// Novel mode: play a gesture of her avatar. Clients start it at
    /// `start_at` (server clock) so every open instance stays in sync.
    /// Live2D: `motion` is `<group>:<index>`. Spine: `tracks` says what
    /// plays on which track, and `motion` names it.
    Animation {
        chat_id: ChatId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        motion: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expression: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tracks: Vec<TrackPart>,
        /// Spine: the outfit she changes into.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skin: Option<String>,
        start_at: DateTime<Utc>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    /// Ask a module to run one of its tools. The module answers through
    /// `POST /v1/tools/results/{call_id}`.
    ToolInvoke {
        call_id: String,
        module_id: String,
        tool: String,
        arguments: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_id: Option<ChatId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user_id: Option<UserId>,
    },
    WatcherIncident {
        kind: String,
        detail: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_id: Option<ChatId>,
    },
    ModuleStatus {
        module_id: String,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    UpdateStatus {
        component: String,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Settings for a module changed; the module should reload them.
    ModuleSettingsChanged {
        module_id: String,
    },
    /// Novel mode: the avatar setup changed (`avatar.*`, the active avatar,
    /// its notes or choices, a runtime). Clients fetch
    /// `GET /v1/avatars/active` again.
    AvatarChanged {
        /// The active avatar id now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// `live2d`, `cubism2` or `spine`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
    },
    /// Old name of [`EngineEvent::AvatarChanged`], sent with it so older
    /// novel pages fetch `GET /v1/live2d/active` again.
    Live2dChanged {
        /// The active model id now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// A person went online, idle or offline on a platform. Admins only.
    UserPresence {
        user_id: UserId,
        #[serde(flatten)]
        presence: PlatformState,
    },
    /// One of her activities was planned, started, moved to its next part,
    /// ended, changed or cancelled. Admins only; fetch it again by `id`.
    ActivityChanged {
        id: ActivityId,
        /// `planned`, `started`, `step`, `ended`, `changed` or `cancelled`.
        change: String,
        title: String,
        /// `planned`, `running`, `done` or `cancelled`.
        status: String,
    },
    /// A contact was added, changed or deleted, by the owner or after a
    /// conversation. Admins only; fetch it again by `id`.
    ContactChanged {
        id: ContactId,
        /// `added`, `changed` or `deleted`.
        change: String,
        name: String,
    },
}

impl EngineEvent {
    pub fn name(&self) -> &'static str {
        match self {
            EngineEvent::MessageOutbound { .. } => "message_outbound",
            EngineEvent::Typing { .. } => "typing",
            EngineEvent::Presence { .. } => "presence",
            EngineEvent::EmotionChanged { .. } => "emotion_changed",
            EngineEvent::SceneChanged { .. } => "scene_changed",
            EngineEvent::Animation { .. } => "animation",
            EngineEvent::ToolInvoke { .. } => "tool_invoke",
            EngineEvent::WatcherIncident { .. } => "watcher_incident",
            EngineEvent::ModuleStatus { .. } => "module_status",
            EngineEvent::UpdateStatus { .. } => "update_status",
            EngineEvent::ModuleSettingsChanged { .. } => "module_settings_changed",
            EngineEvent::AvatarChanged { .. } => "avatar_changed",
            EngineEvent::Live2dChanged { .. } => "live2d_changed",
            EngineEvent::UserPresence { .. } => "user_presence",
            EngineEvent::ActivityChanged { .. } => "activity_changed",
            EngineEvent::ContactChanged { .. } => "contact_changed",
        }
    }
}

/// Event plus routing metadata, as sent over the wire.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventEnvelope {
    /// Monotonic sequence number, lets clients detect gaps.
    pub seq: u64,
    pub at: DateTime<Utc>,
    pub audience: Audience,
    pub event: EngineEvent,
}

/// One Spine animation of an `animation` event and the track it plays on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackPart {
    pub track: u32,
    pub animation: String,
}
