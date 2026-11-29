//! Split memory.
//!
//! - Short memory: one Markdown file read on every activation, rewritten in
//!   the background ([`ShortMemory`]).
//! - Long memory: vector-embedded rows recalled on demand ([`LongMemory`]).
//! - User profiles: one Markdown file per user ([`UserProfiles`]).
//!
//! Every platform shares the same memory. Each long memory row stores the
//! date and time it refers to and her emotional state at that moment.

pub mod files;
pub mod long;
pub mod maintain;
pub mod sanitize;
pub mod topic;

pub use files::{ShortMemory, UserProfiles};
pub use long::{LongMemory, MemoryDraft, Recalled, render_recalled};
pub use maintain::{SessionSummary, TranscriptLine};
pub use topic::TopicTracker;
