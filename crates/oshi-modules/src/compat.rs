//! Which modules can follow the core to a new version.
//!
//! Before a core update the engine checks every enabled module: the
//! installed version may already accept the new core, the store may have
//! a release that does, or the module is left behind. Core auto-update
//! waits while any module would be left behind; a manual update disables
//! those modules with a [`Hold`](crate::installed::Hold) until a
//! compatible release shows up.

use semver::{Op, Version, VersionReq};
use serde::Serialize;

use crate::registry::StoreModule;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompatStatus {
    /// The installed version already accepts the core.
    Installed,
    /// The store has a newer release that accepts the core.
    Store,
    /// Runs from a linked directory; its developer keeps it current.
    Linked,
    /// No release for the core.
    LeftBehind,
}

/// One enabled module checked against a core version.
#[derive(Serialize, Clone, Debug)]
pub struct ModuleCompat {
    pub module: String,
    pub installed: semver::Version,
    /// `engine` range of the installed version; none when its manifest
    /// cannot be read.
    pub needs: Option<VersionReq>,
    pub status: CompatStatus,
    /// The store release that would be installed, for `store`.
    pub release: Option<Version>,
    /// Why the store could not be read. Such a module counts as left behind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct CompatReport {
    pub core: Version,
    pub modules: Vec<ModuleCompat>,
}

impl CompatReport {
    pub fn left_behind(&self) -> Vec<&ModuleCompat> {
        self.modules
            .iter()
            .filter(|m| m.status == CompatStatus::LeftBehind)
            .collect()
    }

    pub fn left_behind_ids(&self) -> Vec<String> {
        self.left_behind()
            .into_iter()
            .map(|m| m.module.clone())
            .collect()
    }

    /// Modules an automatic core update waits for. Without automatic
    /// module updates, a module that needs a store release would stay
    /// held after the restart, so it waits too.
    pub fn auto_waits_for(&self, module_auto_update: bool) -> Vec<String> {
        self.modules
            .iter()
            .filter(|m| {
                m.status == CompatStatus::LeftBehind
                    || (m.status == CompatStatus::Store && !module_auto_update)
            })
            .map(|m| m.module.clone())
            .collect()
    }
}

/// Store releases of an installed module, seen from the running core.
#[derive(Serialize, Clone, Debug, Default)]
pub struct StoreStatus {
    /// Newest release this core can run. May be the installed one.
    pub compatible: Option<Version>,
    /// Newest release above that one which needs a newer core.
    pub needs_core: Option<NeedsCore>,
    /// Why the store could not be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct NeedsCore {
    pub version: Version,
    /// The release's `engine` range.
    pub engine: VersionReq,
    /// Lowest core version in that range.
    pub core: Version,
}

/// Lowest version `req` accepts, or none when it has no lower bound.
pub fn min_core(req: &VersionReq) -> Option<Version> {
    let mut low: Option<Version> = None;
    for c in &req.comparators {
        let v = match c.op {
            Op::Exact | Op::GreaterEq | Op::Tilde | Op::Caret | Op::Wildcard => {
                let mut v = Version::new(c.major, c.minor.unwrap_or(0), c.patch.unwrap_or(0));
                v.pre = c.pre.clone();
                v
            }
            Op::Greater => match (c.minor, c.patch) {
                (None, _) => Version::new(c.major + 1, 0, 0),
                (Some(m), None) => Version::new(c.major, m + 1, 0),
                (Some(m), Some(p)) => Version::new(c.major, m, p + 1),
            },
            _ => continue,
        };
        if low.as_ref().is_none_or(|l| v > *l) {
            low = Some(v);
        }
    }
    low.filter(|v| req.matches(v))
}

/// What the store offers `current` on `engine` for `target`.
pub fn store_status(
    sm: &StoreModule,
    current: &Version,
    engine: &Version,
    target: &str,
    allow_prerelease: bool,
) -> StoreStatus {
    let compatible = sm
        .best_release(engine, target, allow_prerelease)
        .map(|(r, _)| r.version.clone());
    let floor = compatible
        .clone()
        .filter(|c| c > current)
        .unwrap_or_else(|| current.clone());
    let needs_core = sm
        .releases
        .iter()
        .filter(|r| allow_prerelease || r.version.pre.is_empty())
        .filter(|r| r.version > floor && !r.supports_engine(engine))
        .filter(|r| r.artifact_for(target).is_some())
        .filter_map(|r| {
            let core = min_core(&r.engine).filter(|m| m > engine)?;
            Some(NeedsCore {
                version: r.version.clone(),
                engine: r.engine.clone(),
                core,
            })
        })
        .max_by(|a, b| a.version.cmp(&b.version));
    StoreStatus {
        compatible,
        needs_core,
        error: None,
    }
}
