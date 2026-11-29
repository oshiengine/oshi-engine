//! Stance ledger that keeps the character from agreeing with everything.
//!
//! Before she replies, a structured pass ([`extraction_instructions`],
//! [`parse_extraction`]) asks the model which questions or claims in the
//! user's message call for her opinion, and how much she agrees on a 0-10
//! scale. [`StanceLedger::rate`] stores each rating and locks it for a time
//! that grows with how extreme the score is, how stubborn she is and how
//! worked up she was ([`lock_duration`]). While locked, the same statement
//! returns the stored rating, and [`prompt_block`] / [`pushback_block`]
//! tell the model to hold the position. After the lock expires she may
//! revise it; the old rating goes to `revisions`.
//!
//! Matching uses cosine similarity on embeddings when both sides have one,
//! otherwise Jaccard similarity on normalized words with a lower threshold.
//! All functions take the current time as a parameter.

mod json;
mod ledger;
mod prompt;
mod stance;

pub use ledger::{StanceLedger, lock_duration};
pub use prompt::{
    extraction_instructions, format_remaining, invites_opinion, normalize_statement,
    parse_extraction, prompt_block, pushback_block, pushback_detected, rating_instructions,
};
pub use stance::{ExtractedStatement, RateOutcome, RateRequest, Revision, Stance, StatementKind};
