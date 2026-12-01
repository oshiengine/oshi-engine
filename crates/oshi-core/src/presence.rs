//! Whether a person is around on a platform, as she would see it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::platform::Platform;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserState {
    /// Active on the platform right now.
    Online,
    /// The app is open, but they have not done anything for a while.
    Idle,
    #[default]
    Offline,
}

impl UserState {
    pub fn as_str(self) -> &'static str {
        match self {
            UserState::Online => "online",
            UserState::Idle => "idle",
            UserState::Offline => "offline",
        }
    }
}

/// What she can see of someone's presence on a platform, like a real app
/// shows it to a contact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenceShown {
    /// Online, idle (away) and last seen: the web chat, modules that
    /// report presence.
    Full,
    /// Online and last seen, like Telegram.
    LastSeen,
    /// Nothing (email, terminal, novel mode).
    Nothing,
}

/// A person's presence on one platform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlatformState {
    pub platform: Platform,
    pub state: UserState,
    /// When the state began.
    pub since: DateTime<Utc>,
    /// When they last did something there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<DateTime<Utc>>,
    pub shown: PresenceShown,
}

/// `POST /v1/modules/self/presence`: a module whose platform has a
/// presence API says how one account is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresenceReport {
    pub platform: Platform,
    /// The account id on the platform, as in `InboundMessage::sender.id`.
    pub external_id: String,
    pub state: UserState,
    /// When they were last active, when the platform says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active_at: Option<DateTime<Utc>>,
}
