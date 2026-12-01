//! Split memory.
//!
//! - Short memory: one Markdown file read on every activation, rewritten in
//!   the background ([`ShortMemory`]).
//! - Long memory: vector-embedded rows recalled on demand ([`LongMemory`]).
//! - Notes about people: kept on their contacts (`oshi_store::contacts`),
//!   guarded by [`files::guard_note`]. [`UserProfiles`] reads the files they
//!   lived in before.
//!
//! Every platform shares the same memory. Each long memory row stores the
//! date and time it refers to and her emotional state at that moment.

pub mod files;
pub mod long;
pub mod maintain;
pub mod sanitize;
pub mod topic;

pub use files::{ShortMemory, UserProfiles, guard_note};
pub use long::{LongMemory, MemoryDraft, Recalled, render_recalled};
pub use maintain::{PersonDraft, SessionSummary, TranscriptLine};
pub use topic::TopicTracker;
