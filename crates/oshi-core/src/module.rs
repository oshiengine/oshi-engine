//! Wire contract between the engine and module processes.

use serde::{Deserialize, Serialize};

use crate::platform::Platform;

/// What a module tells the engine when it connects (`POST /v1/modules/hello`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleHello {
    pub module_id: String,
    pub version: String,
    /// Platforms this module delivers messages for.
    #[serde(default)]
    pub platforms: Vec<Platform>,
    /// Tools the character can call; invocations arrive as `tool_invoke` events.
    #[serde(default)]
    pub tools: Vec<ModuleTool>,
    /// Feature switches the module adds, with their default state.
    #[serde(default)]
    pub features: Vec<(String, bool)>,
    /// What the platform can deliver besides text, see [`capability`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// Emoji of the stickers the module can send, when it has `stickers`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stickers: Vec<String>,
    /// Link that opens the platform chat with a one-time link code, with
    /// `{code}` in place of the code, e.g. `https://t.me/<bot>?start={code}`.
    /// The person then sends `/link <code>` to the engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_url: Option<String>,
}

/// Values for [`ModuleHello::capabilities`].
pub mod capability {
    /// Outbound stickers chosen by emoji.
    pub const STICKERS: &str = "stickers";
    /// Outbound photos (`Attachment` with a `media_id`). For browser
    /// clients it also means people can send photos.
    pub const PHOTOS: &str = "photos";
    /// Browser clients: people can send voice messages and audio files.
    pub const AUDIO_IN: &str = "audio_in";
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleTool {
    pub name: String,
    pub description: String,
    /// JSON Schema of the arguments.
    pub parameters: serde_json::Value,
    /// Feature that must be on for the user, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
}

/// Environment variables the supervisor sets for every module process.
pub mod env {
    /// Base URL of the engine API, e.g. `http://127.0.0.1:7420`.
    pub const API_URL: &str = "OSHI_API_URL";
    /// Module-level API key.
    pub const API_KEY: &str = "OSHI_API_KEY";
    pub const MODULE_ID: &str = "OSHI_MODULE_ID";
    /// Directory the module may write to.
    pub const DATA_DIR: &str = "OSHI_MODULE_DATA";
}
