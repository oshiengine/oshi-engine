//! Feature switches that can be turned on or off per user.
//!
//! Features are plain strings so modules can declare their own in their
//! manifest. The constants below are the ones the engine itself checks.

/// Talk to the character at all.
pub const CHAT: &str = "chat";
/// Let the character start conversations on her own.
pub const INITIATIVE: &str = "initiative";
/// Remember this user across sessions (long memory and profile).
pub const MEMORY: &str = "memory";
/// Stance ledger: she keeps her opinions instead of agreeing.
pub const STANCE: &str = "stance";
/// Novel mode (shared virtual world).
pub const NOVEL: &str = "novel";
/// Live2D presence inside novel mode.
pub const LIVE2D: &str = "live2d";
/// Browser and internet tools.
pub const BROWSER: &str = "browser";
/// Calendar access.
pub const CALENDAR: &str = "calendar";
/// Images, audio and files in messages.
pub const ATTACHMENTS: &str = "attachments";
/// The travel time tool.
pub const TRAVEL: &str = "travel";
/// She can plan, start and change activities in chats with this person.
pub const ACTIVITIES: &str = "activities";

/// Features known to the engine, with whether they default to on.
pub const BUILTIN: &[(&str, bool)] = &[
    (CHAT, true),
    (INITIATIVE, true),
    (MEMORY, true),
    (STANCE, true),
    (NOVEL, true),
    (LIVE2D, true),
    (BROWSER, false),
    (CALENDAR, false),
    (ATTACHMENTS, true),
    (TRAVEL, false),
    (ACTIVITIES, true),
];
