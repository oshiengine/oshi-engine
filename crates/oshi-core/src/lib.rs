//! Shared contracts for every Oshi Engine crate and module.
//!
//! Everything that crosses a crate or process boundary lives here: ids,
//! messages, events, configuration, scopes and the emotion data model.
//! Behaviour lives in the subsystem crates.

pub mod activity;
pub mod character;
pub mod command;
pub mod config;
pub mod config_schema;
pub mod debug;
pub mod emotion;
pub mod env;
pub mod error;
pub mod event;
pub mod feature;
pub mod hash;
pub mod ids;
pub mod message;
pub mod module;
pub mod net;
pub mod paths;
pub mod platform;
pub mod presence;
pub mod prompts;
pub mod rng;
pub mod scope;
pub mod text;
pub mod time;
pub mod tool;
pub mod user;
pub mod week;

pub use error::{Error, ErrorKind, Result};

/// Engine version, used by modules and the updater for compatibility checks.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");
