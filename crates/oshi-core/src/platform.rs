use std::fmt;

use serde::{Deserialize, Serialize};

/// Name of a messaging surface. Modules may introduce new platforms, so
/// this is an open string with well-known constants.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Platform(pub String);

impl Platform {
    pub const TERMINAL: &'static str = "terminal";
    pub const TELEGRAM: &'static str = "telegram";
    pub const NOVEL: &'static str = "novel";
    pub const WEBCHAT: &'static str = "webchat";
    pub const DISCORD: &'static str = "discord";
    pub const WHATSAPP: &'static str = "whatsapp";
    pub const LINE: &'static str = "line";
    pub const PHONE: &'static str = "phone";
    pub const EMAIL: &'static str = "email";
    pub const OPENAI_API: &'static str = "openai-api";

    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into().to_ascii_lowercase())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Human readable label used inside prompts.
    pub fn label(&self) -> String {
        match self.0.as_str() {
            Self::TERMINAL => "a terminal chat".into(),
            Self::TELEGRAM => "Telegram".into(),
            Self::NOVEL => "the shared virtual world".into(),
            Self::WEBCHAT => "the web chat".into(),
            Self::DISCORD => "Discord".into(),
            Self::WHATSAPP => "WhatsApp".into(),
            Self::LINE => "LINE".into(),
            Self::PHONE => "a phone call or SMS".into(),
            Self::EMAIL => "email".into(),
            Self::OPENAI_API => "an API client".into(),
            other => other.to_string(),
        }
    }

    /// Whether replies on this platform are spoken or written in real time,
    /// which changes pacing and typing simulation.
    pub fn is_realtime(&self) -> bool {
        !matches!(self.0.as_str(), Self::EMAIL)
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for Platform {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

impl From<String> for Platform {
    fn from(s: String) -> Self {
        Self::new(s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChatKind {
    #[default]
    Private,
    Group,
    Channel,
}

impl ChatKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ChatKind::Private => "private",
            ChatKind::Group => "group",
            ChatKind::Channel => "channel",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "group" => ChatKind::Group,
            "channel" => ChatKind::Channel,
            _ => ChatKind::Private,
        }
    }
}

/// A chat as the platform sees it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChatAddress {
    pub platform: Platform,
    /// Chat id as known by the platform (Telegram chat id, Discord channel id, ...).
    pub external_id: String,
}

impl ChatAddress {
    pub fn new(platform: impl Into<Platform>, external_id: impl Into<String>) -> Self {
        Self {
            platform: platform.into(),
            external_id: external_id.into(),
        }
    }
}

impl fmt::Display for ChatAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.platform, self.external_id)
    }
}
