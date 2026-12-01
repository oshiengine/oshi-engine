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
/// Her avatar (a Live2D or Spine model) inside novel mode.
pub const AVATAR: &str = "avatar";
/// Old name of [`AVATAR`]. Overrides and defaults set with it still count.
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
    (AVATAR, true),
    (BROWSER, false),
    (CALENDAR, false),
    (ATTACHMENTS, true),
    (TRAVEL, false),
    (ACTIVITIES, true),
];

/// Old feature names and the ones that replaced them.
pub const ALIASES: &[(&str, &str)] = &[(LIVE2D, AVATAR)];

/// The current name of a feature: `live2d` is `avatar`.
pub fn canonical(name: &str) -> &str {
    ALIASES
        .iter()
        .find(|(old, _)| *old == name)
        .map(|(_, new)| *new)
        .unwrap_or(name)
}

/// Every name a feature is known by, the current one first.
pub fn names_of(name: &str) -> Vec<&str> {
    let name = canonical(name);
    let mut out = vec![name];
    out.extend(
        ALIASES
            .iter()
            .filter(|(_, new)| *new == name)
            .map(|(old, _)| *old),
    );
    out
}
