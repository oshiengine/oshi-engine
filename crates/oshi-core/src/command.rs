//! Chat commands the engine answers itself, as platforms list them.

use serde::{Deserialize, Serialize};

/// One command for a platform's command menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandInfo {
    /// Name without the slash, e.g. `link`.
    pub command: String,
    /// What goes after the name, e.g. `<code>`; empty when nothing does.
    #[serde(default)]
    pub args: String,
    /// One line, in the language that was asked for.
    pub description: String,
}
