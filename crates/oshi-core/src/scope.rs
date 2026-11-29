//! API access control. Every API key carries an access level and an
//! explicit scope list. Levels are presets; scopes are what gets checked.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Scope {
    #[serde(rename = "status:read")]
    StatusRead,
    /// Submit inbound messages (modules on behalf of platform users, or a
    /// user-bound key for itself).
    #[serde(rename = "chat:send")]
    ChatSend,
    #[serde(rename = "chat:read")]
    ChatRead,
    #[serde(rename = "events:subscribe")]
    EventsSubscribe,
    /// Expose tools to the LLM and return their results.
    #[serde(rename = "tools:provide")]
    ToolsProvide,
    #[serde(rename = "users:read")]
    UsersRead,
    #[serde(rename = "users:write")]
    UsersWrite,
    #[serde(rename = "keys:manage")]
    KeysManage,
    #[serde(rename = "character:read")]
    CharacterRead,
    #[serde(rename = "character:write")]
    CharacterWrite,
    #[serde(rename = "memory:read")]
    MemoryRead,
    #[serde(rename = "memory:write")]
    MemoryWrite,
    #[serde(rename = "settings:read")]
    SettingsRead,
    #[serde(rename = "settings:write")]
    SettingsWrite,
    #[serde(rename = "modules:read")]
    ModulesRead,
    #[serde(rename = "modules:manage")]
    ModulesManage,
    #[serde(rename = "system:update")]
    SystemUpdate,
}

impl Scope {
    pub const ALL: [Scope; 17] = [
        Scope::StatusRead,
        Scope::ChatSend,
        Scope::ChatRead,
        Scope::EventsSubscribe,
        Scope::ToolsProvide,
        Scope::UsersRead,
        Scope::UsersWrite,
        Scope::KeysManage,
        Scope::CharacterRead,
        Scope::CharacterWrite,
        Scope::MemoryRead,
        Scope::MemoryWrite,
        Scope::SettingsRead,
        Scope::SettingsWrite,
        Scope::ModulesRead,
        Scope::ModulesManage,
        Scope::SystemUpdate,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Scope::StatusRead => "status:read",
            Scope::ChatSend => "chat:send",
            Scope::ChatRead => "chat:read",
            Scope::EventsSubscribe => "events:subscribe",
            Scope::ToolsProvide => "tools:provide",
            Scope::UsersRead => "users:read",
            Scope::UsersWrite => "users:write",
            Scope::KeysManage => "keys:manage",
            Scope::CharacterRead => "character:read",
            Scope::CharacterWrite => "character:write",
            Scope::MemoryRead => "memory:read",
            Scope::MemoryWrite => "memory:write",
            Scope::SettingsRead => "settings:read",
            Scope::SettingsWrite => "settings:write",
            Scope::ModulesRead => "modules:read",
            Scope::ModulesManage => "modules:manage",
            Scope::SystemUpdate => "system:update",
        }
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Scope {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Scope::ALL
            .into_iter()
            .find(|x| x.as_str() == s.trim())
            .ok_or_else(|| Error::invalid(format!("unknown scope `{s}`")))
    }
}

/// Preset bundles of scopes. Ordered from least to most privileged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessLevel {
    /// Read-only dashboards.
    Viewer,
    /// A person chatting through a client (web chat, custom app). Bound to one user.
    User,
    /// A platform or tool module. Bound to one module id.
    Module,
    /// Manages users, modules and settings.
    Admin,
    /// Everything, including updates and owner keys.
    Owner,
}

impl AccessLevel {
    pub const ALL: [AccessLevel; 5] = [
        AccessLevel::Viewer,
        AccessLevel::User,
        AccessLevel::Module,
        AccessLevel::Admin,
        AccessLevel::Owner,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AccessLevel::Viewer => "viewer",
            AccessLevel::User => "user",
            AccessLevel::Module => "module",
            AccessLevel::Admin => "admin",
            AccessLevel::Owner => "owner",
        }
    }

    /// Default scope set for keys created at this level.
    pub fn default_scopes(self) -> Vec<Scope> {
        use Scope::*;
        match self {
            AccessLevel::Viewer => vec![
                StatusRead,
                SettingsRead,
                ModulesRead,
                CharacterRead,
                UsersRead,
            ],
            AccessLevel::User => vec![
                StatusRead,
                ChatSend,
                ChatRead,
                EventsSubscribe,
                CharacterRead,
            ],
            AccessLevel::Module => vec![
                StatusRead,
                ChatSend,
                EventsSubscribe,
                ToolsProvide,
                UsersRead,
            ],
            AccessLevel::Admin => Scope::ALL
                .into_iter()
                .filter(|s| *s != SystemUpdate)
                .collect(),
            AccessLevel::Owner => Scope::ALL.to_vec(),
        }
    }
}

impl fmt::Display for AccessLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AccessLevel {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        AccessLevel::ALL
            .into_iter()
            .find(|x| x.as_str().eq_ignore_ascii_case(s.trim()))
            .ok_or_else(|| Error::invalid(format!("unknown access level `{s}`")))
    }
}
