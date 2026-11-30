//! Module manifests, store registry, installer and process supervisor.
//!
//! Modules are separate processes (platform bots, web chat, novel mode)
//! that talk to the engine over its API. [`ModuleManager`] installs them
//! from a store index or a local directory, keeps their state and
//! settings under `<data>/modules/<id>/`, and hands running to an attached
//! [`Supervisor`], which spawns, restarts and stops the processes.

pub mod compat;
pub mod installed;
pub mod manager;
pub mod manifest;
pub mod registry;
pub mod supervisor;

pub use compat::{CompatReport, CompatStatus, ModuleCompat, NeedsCore, StoreStatus, min_core};
pub use installed::{Hold, InstalledModule, ModuleInfo, Source, StoreEntry, UiPart};
pub use manager::{Extension, ModuleManager, SECRET_MASK};
pub use manifest::{
    EXTENSION_ATTACHMENTS, Entry, ExtensionSpec, MANIFEST_FILE, Manifest, ModuleKind, ModuleMeta,
    SettingSpec, SettingType, StickerSpec, ThemeSpec, UI_PARTS, UiSpec, valid_id,
};
pub use registry::{Artifact, Index, Registry, Release, StoreModule, current_target};
pub use supervisor::{HealthProbe, KeyProvider, Supervisor};
