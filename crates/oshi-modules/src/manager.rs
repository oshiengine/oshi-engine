//! Installs, updates, rolls back and configures modules.
//!
//! Install and update: resolve the release, download it into
//! `<modules>/.staging`, verify its sha256, unpack it into
//! `<id>/<version>.partial`, check the manifest, move it to `<id>/<version>`.
//! When the module is enabled and a supervisor is attached, the old
//! version is stopped and the new one must connect within
//! `health_timeout_secs`; otherwise the old version is put back and
//! started again, and the new directory is deleted.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use oshi_core::config::ModulesConfig;
use oshi_core::env::EnvVars;
use oshi_core::paths::DataPaths;
use oshi_core::time::{SharedClock, system_clock};
use oshi_core::{Error, Result};
use oshi_update::archive::checksum_eq;
use oshi_update::fsutil::{copy_dir, remove_path};
use semver::Version;
use serde_json::{Map, Value};

use crate::compat::{self, CompatReport, CompatStatus, ModuleCompat, StoreStatus};
use crate::installed::{
    Hold, InstalledModule, ModuleInfo, STAGING_DIR, Source, StoreEntry, UiPart, data_dir,
    installed_ids, load_settings, load_state, module_root, save_settings, save_state, version_dirs,
};
use crate::manifest::{
    MANIFEST_FILE, Manifest, ModuleKind, ModuleMeta, SettingType, check_id, engine_matches,
};
use crate::registry::{Artifact, Index, Registry, Release, current_target};
use crate::supervisor::Supervisor;

/// Shown instead of a secret value. Sending it back keeps the secret.
pub const SECRET_MASK: &str = "••••";

/// Directory names left out when copying a module from a local directory.
const COPY_SKIP: [&str; 3] = ["target", ".git", "node_modules"];

/// Longest wait for a store index in listings and compatibility checks.
const STORE_LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

/// A release unpacked and checked, not yet in place.
struct Staged {
    /// Directory holding `oshi-module.toml`.
    root: PathBuf,
    /// `<version>.partial` to delete afterwards; none for linked modules.
    wrapper: Option<PathBuf>,
    manifest: Manifest,
}

impl Staged {
    fn discard(&self) {
        if let Some(w) = &self.wrapper {
            let _ = remove_path(w);
        }
    }
}

pub struct ModuleManager {
    paths: DataPaths,
    cfg: RwLock<ModulesConfig>,
    engine: Version,
    target: String,
    registry: Registry,
    supervisor: RwLock<Option<Arc<Supervisor>>>,
    op: tokio::sync::Mutex<()>,
    clock: SharedClock,
    /// Bumped whenever modules may have changed on disk.
    changes: tokio::sync::watch::Sender<u64>,
    /// `OSHI_MODULE_<ID>__<KEY>` variables lock module settings.
    env: RwLock<EnvVars>,
}

/// An enabled extension of a UI part.
#[derive(Debug, Clone)]
pub struct Extension {
    pub module: String,
    pub version: Version,
    /// The module directory.
    pub dir: PathBuf,
    /// Its `files` directory, served to clients.
    pub files: Option<PathBuf>,
    pub spec: crate::manifest::ExtensionSpec,
}

/// A module setting set in env.
#[derive(Debug, Clone)]
struct LockedSetting {
    var: String,
    value: Value,
}

/// Reads an env value the way the manifest declares the setting.
fn env_value(kind: SettingType, raw: &str) -> Option<Value> {
    match kind {
        SettingType::String => Some(Value::String(raw.to_string())),
        SettingType::Boolean => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(Value::Bool(true)),
            "false" | "0" | "no" | "off" => Some(Value::Bool(false)),
            _ => None,
        },
        SettingType::Integer => raw.trim().parse::<i64>().ok().map(Value::from),
        SettingType::Number => raw.trim().parse::<f64>().ok().map(Value::from),
        SettingType::Array => match oshi_core::env::parse_module_value(raw) {
            Some(v @ toml::Value::Array(_)) => serde_json::to_value(v).ok(),
            // Plain text: a comma separated list.
            _ => Some(Value::Array(
                raw.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| Value::String(s.to_string()))
                    .collect(),
            )),
        },
        SettingType::Object => match oshi_core::env::parse_module_value(raw) {
            Some(v @ toml::Value::Table(_)) => serde_json::to_value(v).ok(),
            _ => serde_json::from_str::<Value>(raw)
                .ok()
                .filter(Value::is_object),
        },
    }
}

/// Bumps the change counter when dropped, so every exit path of a
/// mutating call counts.
struct ChangeGuard<'a>(&'a tokio::sync::watch::Sender<u64>);

impl Drop for ChangeGuard<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n = n.wrapping_add(1));
    }
}

impl ModuleManager {
    pub fn open(paths: &DataPaths, cfg: ModulesConfig, engine_version: Version) -> Result<Self> {
        std::fs::create_dir_all(paths.modules_dir())?;
        let m = Self {
            paths: paths.clone(),
            cfg: RwLock::new(cfg),
            engine: engine_version,
            target: current_target(),
            registry: Registry::new(),
            supervisor: RwLock::new(None),
            op: tokio::sync::Mutex::new(()),
            clock: system_clock(),
            changes: tokio::sync::watch::channel(0).0,
            env: RwLock::new(EnvVars::default()),
        };
        m.recover();
        Ok(m)
    }

    /// Env variables to read `OSHI_MODULE_<ID>__<KEY>` from.
    pub fn set_env(&self, vars: EnvVars) {
        if let Ok(mut e) = self.env.write() {
            *e = vars;
        }
    }

    /// Settings of `id` set in env, checked against its manifest. Values
    /// that do not fit are logged and skipped.
    fn locked_settings(&self, id: &str, man: &Manifest) -> BTreeMap<String, LockedSetting> {
        let Ok(vars) = self.env.read() else {
            return BTreeMap::new();
        };
        let mut out = BTreeMap::new();
        for (key, var, raw) in oshi_core::env::module_settings(&vars, id) {
            let Some(spec) = man.settings.get(&key) else {
                tracing::warn!(%var, module = id, "no such module setting, ignored");
                continue;
            };
            match env_value(spec.kind, &raw).filter(|v| spec.problem(&key, v).is_none()) {
                Some(value) => {
                    out.insert(key, LockedSetting { var, value });
                }
                None => {
                    tracing::warn!(%var, module = id, "value does not fit the setting, ignored")
                }
            }
        }
        out
    }

    /// Stored settings with the env values on top.
    fn settings_with_env(&self, id: &str, man: &Manifest) -> Result<Value> {
        let mut stored = load_settings(&self.paths, id)?;
        let locked = self.locked_settings(id, man);
        if locked.is_empty() {
            return Ok(stored);
        }
        if !stored.is_object() {
            stored = Value::Object(Map::new());
        }
        if let Value::Object(o) = &mut stored {
            for (k, l) in locked {
                o.insert(k, l.value);
            }
        }
        Ok(stored)
    }

    /// Settings of `id` set in env: key to variable name.
    pub fn locked(&self, id: &str) -> Result<BTreeMap<String, String>> {
        let st = self.require(id)?;
        let man = Manifest::load(&st.dir(&self.paths))?;
        Ok(self
            .locked_settings(id, &man)
            .into_iter()
            .map(|(k, l)| (k, l.var))
            .collect())
    }

    /// Clock for `installed_at` / `updated_at`.
    pub fn with_clock(mut self, clock: SharedClock) -> Self {
        self.clock = clock;
        self
    }

    /// Artifact target to install, `<arch>-<os>` by default.
    pub fn with_target(mut self, target: &str) -> Self {
        self.target = target.to_string();
        self
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn engine_version(&self) -> &Version {
        &self.engine
    }

    /// Yields after every install, removal, enable, disable, update, hold
    /// and rollback, e.g. to refresh [`ModuleManager::ui_platforms`].
    pub fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn change(&self) -> ChangeGuard<'_> {
        ChangeGuard(&self.changes)
    }

    /// Without a supervisor, install and enable only change state on disk.
    pub fn attach_supervisor(&self, sup: Arc<Supervisor>) {
        if let Ok(mut s) = self.supervisor.write() {
            *s = Some(sup);
        }
    }

    fn sup(&self) -> Option<Arc<Supervisor>> {
        self.supervisor.read().ok().and_then(|s| s.clone())
    }

    pub fn config(&self) -> ModulesConfig {
        self.cfg.read().map(|c| c.clone()).unwrap_or_default()
    }

    /// Applies saved `modules` settings, also to the attached supervisor.
    /// The next store lookup, install or health check uses them.
    pub fn set_config(&self, cfg: ModulesConfig) {
        if let Some(sup) = self.sup() {
            sup.set_config(cfg.clone());
        }
        if let Ok(mut c) = self.cfg.write() {
            *c = cfg;
        }
    }

    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.clock.now()
    }

    fn health_timeout(&self) -> Duration {
        Duration::from_secs(self.config().health_timeout_secs.max(1))
    }

    /// Store index with a time limit, so an offline store cannot stall
    /// listings and update checks.
    async fn fetch_index(&self, url: &str) -> Result<Index> {
        tokio::time::timeout(STORE_LOOKUP_TIMEOUT, self.registry.fetch(url))
            .await
            .map_err(|_| {
                Error::timeout(format!(
                    "store {url} did not answer within {}s",
                    STORE_LOOKUP_TIMEOUT.as_secs()
                ))
            })?
    }

    fn allow_pre(&self, current: Option<&Version>) -> bool {
        !self.engine.pre.is_empty() || current.is_some_and(|c| !c.pre.is_empty())
    }

    /// Cleans up after an interrupted install.
    fn recover(&self) {
        let _ = remove_path(&self.paths.modules_dir().join(STAGING_DIR));
        let Ok(rd) = std::fs::read_dir(self.paths.modules_dir()) else {
            return;
        };
        for m in rd.flatten() {
            let Some(id) = m.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !crate::manifest::valid_id(&id) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(m.path()) else {
                continue;
            };
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.ends_with(".partial") {
                    let _ = remove_path(&e.path());
                } else if let Some(v) = name.strip_prefix('.').and_then(|n| n.strip_suffix(".old"))
                {
                    let back = m.path().join(v);
                    if back.exists() {
                        let _ = remove_path(&e.path());
                    } else {
                        let _ = std::fs::rename(e.path(), back);
                    }
                }
            }
        }
    }

    /// Starts every enabled module. An enabled module whose installed
    /// manifest does not accept this core is held instead (it was left
    /// behind by a core update or a swapped binary). A held module whose
    /// manifest accepts this core again (the core went back) is enabled.
    /// Holds are applied even without a supervisor; starting needs one.
    pub async fn start_enabled(&self) {
        let _g = self.op.lock().await;
        let sup = self.sup();
        for id in installed_ids(&self.paths) {
            let Ok(Some(mut st)) = load_state(&self.paths, &id) else {
                continue;
            };
            let dir = st.dir(&self.paths);
            let fits = Manifest::load(&dir)
                .ok()
                .map(|m| engine_matches(&m.module.engine, &self.engine));
            if let Some(h) = &st.held {
                if fits != Some(true) {
                    if h.core != self.engine {
                        st.held = Some(Hold {
                            core: self.engine.clone(),
                            since: h.since,
                        });
                        let _ = save_state(&self.paths, &st);
                    }
                    continue;
                }
                tracing::info!(module = %id, "module runs on this core again, enabling it");
                st.held = None;
                st.enabled = true;
                if let Err(e) = save_state(&self.paths, &st) {
                    tracing::warn!(module = %id, error = %e, "could not save module state");
                    continue;
                }
            }
            if !st.enabled {
                continue;
            }
            if fits == Some(false) && !st.source.is_link() {
                tracing::warn!(
                    module = %id,
                    version = %st.current,
                    core = %self.engine,
                    "module does not run on this core, holding it until a compatible release"
                );
                st.enabled = false;
                st.held = Some(Hold {
                    core: self.engine.clone(),
                    since: self.now(),
                });
                let _ = save_state(&self.paths, &st);
                if let Some(sup) = &sup {
                    sup.report(&id, "held", Some(&self.engine.to_string()));
                }
                continue;
            }
            let Some(sup) = &sup else {
                continue;
            };
            let r = async {
                let man = Manifest::load(&dir)?;
                man.validate(&self.engine)?;
                let missing = man.missing_required(&self.settings_with_env(&id, &man)?);
                if !missing.is_empty() {
                    return Err(Error::invalid(format!(
                        "configure required settings: {}",
                        missing.join(", ")
                    )));
                }
                sup.start(&id, &dir, &man).await
            }
            .await;
            if let Err(e) = r {
                tracing::warn!(module = %id, error = %e, "module not started");
                st.last_error = Some(e.message.clone());
                let _ = save_state(&self.paths, &st);
            }
        }
    }

    pub async fn stop_all(&self) {
        if let Some(sup) = self.sup() {
            sup.stop_all().await;
        }
    }

    pub fn list(&self) -> Vec<ModuleInfo> {
        installed_ids(&self.paths)
            .into_iter()
            .filter_map(|id| match load_state(&self.paths, &id) {
                Ok(Some(st)) => Some(self.info(st)),
                Ok(None) => None,
                Err(e) => {
                    tracing::warn!(module = %id, error = %e, "unreadable module state");
                    None
                }
            })
            .collect()
    }

    pub fn get(&self, id: &str) -> Result<ModuleInfo> {
        Ok(self.info(self.require(id)?))
    }

    pub fn installed(&self, id: &str) -> Result<Option<InstalledModule>> {
        check_id(id)?;
        load_state(&self.paths, id)
    }

    fn require(&self, id: &str) -> Result<InstalledModule> {
        check_id(id)?;
        load_state(&self.paths, id)?
            .ok_or_else(|| Error::not_found(format!("module `{id}` is not installed")))
    }

    fn info(&self, mut st: InstalledModule) -> ModuleInfo {
        let sup = self.sup();
        let running = sup.as_ref().is_some_and(|s| s.is_running(&st.id));
        let last = sup.as_ref().and_then(|s| s.status(&st.id));
        let dir = st.dir(&self.paths);
        match Manifest::load(&dir) {
            Ok(manifest) => {
                let missing = self
                    .settings_with_env(&st.id, &manifest)
                    .map(|s| manifest.missing_required(&s))
                    .unwrap_or_default();
                let status = if running {
                    match last.as_deref() {
                        Some(s @ ("starting" | "running" | "rolled_back")) => s.to_string(),
                        _ => "running".into(),
                    }
                } else if st.held.is_some() {
                    "held".into()
                } else if !st.enabled {
                    "disabled".into()
                } else if !manifest.has_process() {
                    "active".into()
                } else if let Some(s @ ("crashed" | "failed")) = last.as_deref() {
                    s.to_string()
                } else if st.last_error.is_some() {
                    "error".into()
                } else {
                    "stopped".into()
                };
                ModuleInfo {
                    installed: st,
                    manifest,
                    running,
                    status,
                    missing_settings: missing,
                    store: None,
                }
            }
            Err(e) => {
                let manifest = placeholder(&st);
                if st.last_error.is_none() {
                    st.last_error = Some(e.message.clone());
                }
                ModuleInfo {
                    installed: st,
                    manifest,
                    running,
                    status: "broken".into(),
                    missing_settings: Vec::new(),
                    store: None,
                }
            }
        }
    }

    /// Enabled modules that are not held and whose manifest loads and fits
    /// this core, in id order, with their directory.
    fn active_manifests(&self) -> impl Iterator<Item = (String, PathBuf, Manifest)> + '_ {
        installed_ids(&self.paths).into_iter().filter_map(|id| {
            let st = load_state(&self.paths, &id).ok().flatten()?;
            if !st.enabled || st.held.is_some() {
                return None;
            }
            let dir = st.dir(&self.paths);
            let man = Manifest::load(&dir).ok()?;
            man.validate(&self.engine).is_ok().then_some((id, dir, man))
        })
    }

    /// UI parts of enabled modules, by module id. When two modules claim
    /// the same route, the first id wins.
    pub fn ui_parts(&self) -> Vec<UiPart> {
        let mut out: Vec<UiPart> = Vec::new();
        for (id, dir, man) in self.active_manifests() {
            let Some(ui) = man.ui else {
                continue;
            };
            if out.iter().any(|p| p.route == ui.route) {
                continue;
            }
            let index = dir.join(ui.entry_path());
            let root = index.parent().map(Path::to_path_buf).unwrap_or(dir);
            out.push(UiPart {
                part: ui.part(&id),
                module: id,
                route: ui.route,
                standalone: ui.standalone,
                root,
                index,
            });
        }
        out
    }

    /// Enabled extensions of the UI module `target`, in id order.
    pub fn extensions_of(&self, target: &str) -> Vec<Extension> {
        self.active_manifests()
            .filter_map(|(id, dir, man)| {
                let spec = man.extension.filter(|s| s.extends == target)?;
                let files = spec.files_dir().map(|f| dir.join(f));
                Some(Extension {
                    module: id,
                    version: man.module.version,
                    dir,
                    files,
                    spec,
                })
            })
            .collect()
    }

    /// Platforms of enabled modules without a process, by module id. Such a
    /// module never says hello; its browser clients post as users, so its
    /// manifest `platforms` count as active while it is enabled.
    pub fn ui_platforms(&self) -> Vec<(String, Vec<String>)> {
        self.active_manifests()
            .filter(|(_, _, man)| !man.has_process() && !man.module.platforms.is_empty())
            .map(|(id, _, man)| (id, man.module.platforms))
            .collect()
    }

    /// The enabled module other than `except` that serves `route`.
    fn route_owner(&self, route: &str, except: &str) -> Option<String> {
        self.ui_parts()
            .into_iter()
            .find(|p| p.route == route && p.module != except)
            .map(|p| p.module)
    }

    fn route_clash(&self, man: &Manifest) -> Option<String> {
        let ui = man.ui.as_ref()?;
        let other = self.route_owner(&ui.route, &man.module.id)?;
        Some(format!(
            "{} is already served by {other}; disable it to use {}",
            ui.route, man.module.id
        ))
    }

    /// Like [`ModuleManager::list`], with what the store offers each store
    /// install on this core: the newest compatible release and the newest
    /// one that needs a newer core. Each index is read once.
    pub async fn list_with_store(&self) -> Vec<ModuleInfo> {
        let mut list = self.list();
        let mut indexes: HashMap<String, std::result::Result<Index, String>> = HashMap::new();
        for info in &mut list {
            let Source::Store { registry } = &info.installed.source else {
                continue;
            };
            if !indexes.contains_key(registry) {
                let r = self.fetch_index(registry).await.map_err(|e| e.message);
                indexes.insert(registry.clone(), r);
            }
            let st = &info.installed;
            info.store = Some(match &indexes[registry] {
                Ok(idx) => match idx.find(&st.id) {
                    Some(sm) => compat::store_status(
                        sm,
                        &st.current,
                        &self.engine,
                        &self.target,
                        self.allow_pre(Some(&st.current)),
                    ),
                    None => StoreStatus {
                        error: Some(format!("{} is no longer in the store", st.id)),
                        ..StoreStatus::default()
                    },
                },
                Err(e) => StoreStatus {
                    error: Some(e.clone()),
                    ..StoreStatus::default()
                },
            });
        }
        list
    }

    /// Checks every enabled module against core `core`: does the installed
    /// version accept it, or does the store have a newer release that
    /// does? Linked modules always pass. A module whose store cannot be
    /// read counts as left behind.
    pub async fn check_core(&self, core: &Version) -> CompatReport {
        let mut indexes: HashMap<String, std::result::Result<Index, String>> = HashMap::new();
        let mut modules = Vec::new();
        for id in installed_ids(&self.paths) {
            let Ok(Some(st)) = load_state(&self.paths, &id) else {
                continue;
            };
            if !st.enabled {
                continue;
            }
            let needs = Manifest::load(&st.dir(&self.paths))
                .ok()
                .map(|m| m.module.engine);
            let mut c = ModuleCompat {
                module: id.clone(),
                installed: st.current.clone(),
                needs: needs.clone(),
                status: CompatStatus::LeftBehind,
                release: None,
                error: None,
            };
            if st.source.is_link() {
                c.status = CompatStatus::Linked;
            } else if needs.as_ref().is_some_and(|n| engine_matches(n, core)) {
                c.status = CompatStatus::Installed;
            } else if let Source::Store { registry } = &st.source {
                if !indexes.contains_key(registry) {
                    let r = self.fetch_index(registry).await.map_err(|e| e.message);
                    indexes.insert(registry.clone(), r);
                }
                match &indexes[registry] {
                    Ok(idx) => {
                        let pre = !core.pre.is_empty() || !st.current.pre.is_empty();
                        if let Some((r, _)) = idx
                            .find(&id)
                            .and_then(|sm| sm.best_release(core, &self.target, pre))
                            && r.version > st.current
                        {
                            c.status = CompatStatus::Store;
                            c.release = Some(r.version.clone());
                        }
                    }
                    Err(e) => c.error = Some(e.clone()),
                }
            }
            modules.push(c);
        }
        CompatReport {
            core: core.clone(),
            modules,
        }
    }

    /// Disables `ids` until they have a release for `core`. Modules that
    /// are already disabled or linked are skipped. Returns the ids held.
    pub async fn hold(&self, ids: &[String], core: &Version) -> Result<Vec<String>> {
        let _g = self.op.lock().await;
        let _c = self.change();
        let mut out = Vec::new();
        for id in ids {
            check_id(id)?;
            let Some(mut st) = load_state(&self.paths, id)? else {
                continue;
            };
            if !st.enabled || st.source.is_link() {
                continue;
            }
            st.enabled = false;
            st.held = Some(Hold {
                core: core.clone(),
                since: self.now(),
            });
            save_state(&self.paths, &st)?;
            tracing::info!(module = %id, core = %core, "module held until it has a release for the new core");
            if let Some(sup) = self.sup() {
                sup.report(id, "held", Some(&core.to_string()));
            }
            out.push(id.clone());
        }
        Ok(out)
    }

    /// Undoes [`ModuleManager::hold`] for `core`, e.g. when the core update
    /// failed before the binary was replaced.
    pub async fn unhold(&self, ids: &[String], core: &Version) -> Result<()> {
        let _g = self.op.lock().await;
        let _c = self.change();
        for id in ids {
            check_id(id)?;
            let Some(mut st) = load_state(&self.paths, id)? else {
                continue;
            };
            if st.held.as_ref().is_some_and(|h| &h.core == core) {
                st.held = None;
                st.enabled = true;
                save_state(&self.paths, &st)?;
            }
        }
        Ok(())
    }

    /// Store modules matching `query` (id, name or description).
    pub async fn store(&self, query: Option<&str>) -> Result<Vec<StoreEntry>> {
        let idx = self.registry.fetch(&self.config().registry_url).await?;
        let q = query.unwrap_or("");
        Ok(idx
            .modules
            .into_iter()
            .filter(|m| crate::manifest::valid_id(&m.id) && m.matches(q))
            .map(|m| {
                let installed = load_state(&self.paths, &m.id)
                    .ok()
                    .flatten()
                    .map(|s| s.current);
                let latest = m
                    .best_release(
                        &self.engine,
                        &self.target,
                        self.allow_pre(installed.as_ref()),
                    )
                    .map(|(r, _)| r.version.clone());
                StoreEntry {
                    compatible: latest.is_some(),
                    installed,
                    latest,
                    module: m,
                }
            })
            .collect())
    }

    /// Installs from the store: the newest fitting release, or `version`.
    /// Installing the version already present is a no-op.
    pub async fn install(&self, id: &str, version: Option<Version>) -> Result<InstalledModule> {
        let registry = self.config().registry_url;
        self.install_from(&registry, &registry, id, version).await
    }

    /// Installs the modules `wanted` (or every module with `all`) from a
    /// store bundled with the engine, e.g. in the Docker image. Each module
    /// is tried once per data directory, so a module the owner removed later
    /// does not come back. Installed modules update from the configured
    /// store afterwards.
    pub async fn install_bundled(
        &self,
        index: &str,
        wanted: &[String],
    ) -> Vec<(String, Result<InstalledModule>)> {
        let marker = self.paths.modules_dir().join(".bundled.json");
        let mut done: Vec<String> = std::fs::read(&marker)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let ids: Vec<String> = if wanted.iter().any(|w| w == "all") {
            match self.registry.fetch(index).await {
                Ok(idx) => idx.modules.iter().map(|m| m.id.clone()).collect(),
                Err(e) => return vec![("all".into(), Err(e))],
            }
        } else {
            wanted.to_vec()
        };
        let online = self.config().registry_url;
        let mut out = Vec::new();
        for id in ids {
            if done.contains(&id) {
                continue;
            }
            if load_state(&self.paths, &id).ok().flatten().is_some() {
                done.push(id);
                continue;
            }
            let r = self.install_from(index, &online, &id, None).await;
            // A module that cannot run without settings is still installed.
            if r.is_ok() || load_state(&self.paths, &id).ok().flatten().is_some() {
                done.push(id.clone());
            }
            out.push((id, r));
        }
        if let Ok(raw) = serde_json::to_vec(&done) {
            let _ = oshi_core::paths::write_atomic(&marker, &raw);
        }
        out
    }

    /// Installs from the store at `fetch_from` and records `record_as` as
    /// the store the module updates from.
    async fn install_from(
        &self,
        fetch_from: &str,
        record_as: &str,
        id: &str,
        version: Option<Version>,
    ) -> Result<InstalledModule> {
        check_id(id)?;
        let _g = self.op.lock().await;
        let _c = self.change();
        let registry = fetch_from.to_string();
        let existing = load_state(&self.paths, id)?;
        let idx = self.registry.fetch(&registry).await?;
        let sm = idx
            .find(id)
            .ok_or_else(|| Error::not_found(format!("no module `{id}` in the store")))?;
        let (rel, art) = match &version {
            Some(v) => {
                let r = sm
                    .release(v)
                    .ok_or_else(|| Error::not_found(format!("{id} has no release {v}")))?;
                if !r.supports_engine(&self.engine) {
                    return Err(Error::conflict(format!(
                        "{id} {v} needs engine {}, this is {}",
                        r.engine, self.engine
                    )));
                }
                let a = r.artifact_for(&self.target).ok_or_else(|| {
                    Error::not_found(format!("{id} {v} has no build for {}", self.target))
                })?;
                (r, a)
            }
            None => sm
                .best_release(
                    &self.engine,
                    &self.target,
                    self.allow_pre(existing.as_ref().map(|e| &e.current)),
                )
                .ok_or_else(|| {
                    Error::not_found(format!(
                        "no release of {id} works with engine {} on {}",
                        self.engine, self.target
                    ))
                })?,
        };
        if let Some(ex) = &existing
            && ex.current == rel.version
            && matches!(ex.source, Source::Store { .. })
            && ex.dir(&self.paths).is_dir()
        {
            return Ok(ex.clone());
        }
        let staged = self.fetch_release(id, &registry, rel, art).await?;
        self.commit(
            id,
            staged,
            existing,
            Source::Store {
                registry: record_as.to_string(),
            },
        )
        .await
    }

    /// Installs from a local directory with an `oshi-module.toml`. Copies it
    /// (without `target/`, `.git/`, `node_modules/`) unless `link`, in which
    /// case the module runs from `dir`.
    pub async fn install_path(&self, dir: &Path, link: bool) -> Result<InstalledModule> {
        let _g = self.op.lock().await;
        let _c = self.change();
        let src = dir
            .canonicalize()
            .map_err(|e| Error::from(e).context(dir.display()))?;
        let manifest = Manifest::load(&src)?;
        manifest.validate(&self.engine)?;
        let id = manifest.module.id.clone();
        let existing = load_state(&self.paths, &id)?;
        let staged = if link {
            Staged {
                root: src.clone(),
                wrapper: None,
                manifest,
            }
        } else {
            let fresh = !module_root(&self.paths, &id).exists();
            let partial =
                module_root(&self.paths, &id).join(format!("{}.partial", manifest.module.version));
            remove_path(&partial)?;
            let (s, p) = (src.clone(), partial.clone());
            let copied = tokio::task::spawn_blocking(move || {
                copy_dir(&s, &p, &|rel: &Path| {
                    rel.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| COPY_SKIP.contains(&n))
                })
            })
            .await
            .map_err(|e| Error::internal(format!("copy task: {e}")))?;
            if let Err(e) = copied {
                self.cleanup_partial(&id, &partial, fresh);
                return Err(e);
            }
            Staged {
                root: partial.clone(),
                wrapper: Some(partial),
                manifest,
            }
        };
        self.commit(&id, staged, existing, Source::Path { path: src, link })
            .await
    }

    /// Stops the module and deletes everything under `<modules>/<id>`,
    /// including settings and data. A linked source directory is left alone.
    pub async fn remove(&self, id: &str) -> Result<()> {
        check_id(id)?;
        let _g = self.op.lock().await;
        let _c = self.change();
        let root = module_root(&self.paths, id);
        if !root.exists() {
            return Err(Error::not_found(format!("module `{id}` is not installed")));
        }
        if let Some(sup) = self.sup() {
            sup.stop(id).await;
        }
        remove_path(&root)?;
        tracing::info!(module = id, "module removed");
        Ok(())
    }

    /// Enables and starts a module. Fails when required settings are missing.
    pub async fn enable(&self, id: &str) -> Result<()> {
        let _g = self.op.lock().await;
        let _c = self.change();
        let mut st = self.require(id)?;
        let dir = st.dir(&self.paths);
        let man = Manifest::load(&dir)?;
        man.validate(&self.engine)?;
        check_ui_files(&man, &dir)?;
        let missing = man.missing_required(&self.settings_with_env(id, &man)?);
        if !missing.is_empty() {
            return Err(Error::invalid(format!(
                "configure required settings: {}",
                missing.join(", ")
            )));
        }
        if let Some(clash) = self.route_clash(&man) {
            return Err(Error::conflict(clash));
        }
        let held = st.held.take();
        st.enabled = true;
        st.last_error = None;
        save_state(&self.paths, &st)?;
        if let Some(sup) = self.sup()
            && !sup.is_running(id)
            && let Err(e) = sup.start(id, &dir, &man).await
        {
            st.enabled = false;
            st.held = held;
            st.last_error = Some(e.message.clone());
            save_state(&self.paths, &st)?;
            return Err(e);
        }
        Ok(())
    }

    /// Disables and stops a module. Also drops a hold, so the module is
    /// not enabled again by an update.
    pub async fn disable(&self, id: &str) -> Result<()> {
        let _g = self.op.lock().await;
        let _c = self.change();
        let mut st = self.require(id)?;
        st.enabled = false;
        st.held = None;
        save_state(&self.paths, &st)?;
        if let Some(sup) = self.sup() {
            sup.stop(id).await;
        }
        Ok(())
    }

    /// Updates to the newest fitting store release. `None` when already
    /// up to date or installed from a directory. A held module that gets
    /// a release for this core is started and enabled again.
    pub async fn update(&self, id: &str) -> Result<Option<Version>> {
        let _g = self.op.lock().await;
        let _c = self.change();
        let st = self.require(id)?;
        let Source::Store { registry } = st.source.clone() else {
            return Ok(None);
        };
        let idx = self.registry.fetch(&registry).await?;
        let sm = idx
            .find(id)
            .ok_or_else(|| Error::not_found(format!("{id} is no longer in the store")))?;
        let Some((rel, art)) = sm.best_release(
            &self.engine,
            &self.target,
            self.allow_pre(Some(&st.current)),
        ) else {
            return Ok(None);
        };
        if rel.version <= st.current {
            return Ok(None);
        }
        let staged = self.fetch_release(id, &registry, rel, art).await?;
        let new = self
            .commit(id, staged, Some(st), Source::Store { registry })
            .await?;
        Ok(Some(new.current))
    }

    pub async fn update_all(&self) -> Vec<(String, Result<Option<Version>>)> {
        let mut out = Vec::new();
        for id in installed_ids(&self.paths) {
            let r = self.update(&id).await;
            out.push((id, r));
        }
        out
    }

    /// Like [`ModuleManager::update_all`], for held modules only.
    pub async fn update_held(&self) -> Vec<(String, Result<Option<Version>>)> {
        let mut out = Vec::new();
        for id in self.held_ids() {
            let r = self.update(&id).await;
            out.push((id, r));
        }
        out
    }

    /// Modules waiting for a release for this core.
    pub fn held_ids(&self) -> Vec<String> {
        installed_ids(&self.paths)
            .into_iter()
            .filter(|id| {
                load_state(&self.paths, id)
                    .ok()
                    .flatten()
                    .is_some_and(|s| s.held.is_some())
            })
            .collect()
    }

    /// Switches to the previous version and restarts the module.
    pub async fn rollback(&self, id: &str) -> Result<Version> {
        let _g = self.op.lock().await;
        let _c = self.change();
        let mut st = self.require(id)?;
        if st.source.is_link() {
            return Err(Error::invalid(format!(
                "{id} runs from a linked directory and has no versions"
            )));
        }
        let prev = st
            .previous
            .clone()
            .ok_or_else(|| Error::conflict(format!("{id} has no previous version")))?;
        let dir = self.paths.module_dir(id, &prev.to_string());
        if !dir.is_dir() {
            return Err(Error::not_found(format!(
                "{id} {prev} is no longer on disk"
            )));
        }
        let man = Manifest::load(&dir)?;
        man.validate(&self.engine)?;
        // A held module whose previous version runs on this core resumes.
        let resume = st.held.is_some();
        if (st.enabled || resume)
            && let Some(sup) = self.sup()
        {
            sup.stop(id).await;
            if let Err(e) = sup.start(id, &dir, &man).await {
                let cur = st.dir(&self.paths);
                if !resume
                    && let Ok(cm) = Manifest::load(&cur)
                    && let Err(e2) = sup.start(id, &cur, &cm).await
                {
                    tracing::warn!(module = id, error = %e2, "restarting the current version failed");
                }
                return Err(e);
            }
        }
        if resume {
            st.held = None;
            st.enabled = true;
        }
        st.previous = Some(st.current.clone());
        st.current = prev.clone();
        st.updated_at = self.now();
        st.last_error = None;
        save_state(&self.paths, &st)?;
        tracing::info!(module = id, version = %prev, "module rolled back");
        Ok(prev)
    }

    /// The values of every secret setting of every installed module, env
    /// values included. For masking, never to show.
    pub fn secret_values(&self) -> Vec<String> {
        let mut out = Vec::new();
        for st in installed_ids(&self.paths)
            .into_iter()
            .filter_map(|id| load_state(&self.paths, &id).ok().flatten())
        {
            let Ok(man) = Manifest::load(&st.dir(&self.paths)) else {
                continue;
            };
            let Ok(eff) = self.settings(&st.id, false) else {
                continue;
            };
            for (k, spec) in &man.settings {
                if spec.secret
                    && let Some(v) = eff.get(k).and_then(|v| v.as_str())
                    && !v.trim().is_empty()
                {
                    out.push(v.to_string());
                }
            }
        }
        out
    }

    /// Settings with defaults filled. With `mask_secrets`, set secrets
    /// read as [`SECRET_MASK`].
    pub fn settings(&self, id: &str, mask_secrets: bool) -> Result<Value> {
        let st = self.require(id)?;
        let man = Manifest::load(&st.dir(&self.paths))?;
        let eff = man.effective_settings(&self.settings_with_env(id, &man)?);
        Ok(if mask_secrets { mask(&man, eff) } else { eff })
    }

    /// Merges `patch` into the stored settings. A secret sent as
    /// [`SECRET_MASK`] keeps its value; `null` resets a key to its default.
    /// Saves with mode 0600, restarts the module when it is enabled and
    /// returns the masked result.
    pub async fn set_settings(&self, id: &str, patch: Value) -> Result<Value> {
        let _g = self.op.lock().await;
        let mut st = self.require(id)?;
        let dir = st.dir(&self.paths);
        let man = Manifest::load(&dir)?;
        let Value::Object(patch) = patch else {
            return Err(Error::invalid("settings must be a JSON object"));
        };
        let stored = load_settings(&self.paths, id)?;
        let mut merged: Map<String, Value> = stored
            .as_object()
            .map(|o| {
                o.iter()
                    .filter(|(k, v)| {
                        man.settings
                            .get(k.as_str())
                            .is_some_and(|s| s.kind.accepts(v))
                    })
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let locked = self.locked_settings(id, &man);
        for (k, v) in patch {
            let secret = man.settings.get(&k).is_some_and(|s| s.secret);
            if secret && v.as_str() == Some(SECRET_MASK) {
                continue;
            }
            // Set in env: env wins, the stored value stays as it was.
            if locked.contains_key(&k) {
                continue;
            }
            if v.is_null() {
                merged.remove(&k);
            } else {
                merged.insert(k, v);
            }
        }
        let mut with_env = merged.clone();
        for (k, l) in &locked {
            with_env.insert(k.clone(), l.value.clone());
        }
        let merged = Value::Object(merged);
        man.check_settings(&merged, false)?;
        let missing = man.missing_required(&Value::Object(with_env.clone()));
        if st.enabled && !missing.is_empty() {
            return Err(Error::invalid(format!(
                "{} is required while {id} is enabled",
                missing.join(", ")
            )));
        }
        save_settings(&self.paths, id, &merged)?;
        if missing.is_empty()
            && st
                .last_error
                .as_deref()
                .is_some_and(|e| e.starts_with("configure required settings"))
        {
            st.last_error = None;
            save_state(&self.paths, &st)?;
        }
        if st.enabled
            && let Some(sup) = self.sup()
            && let Err(e) = sup.start(id, &dir, &man).await
        {
            tracing::warn!(module = id, error = %e, "restart after settings change failed");
            st.last_error = Some(e.message.clone());
            save_state(&self.paths, &st)?;
        }
        Ok(mask(&man, man.effective_settings(&Value::Object(with_env))))
    }

    fn cleanup_partial(&self, id: &str, partial: &Path, fresh: bool) {
        let _ = remove_path(partial);
        if fresh {
            let _ = std::fs::remove_dir(module_root(&self.paths, id));
        }
    }

    /// Download, verify, unpack and check one release.
    async fn fetch_release(
        &self,
        id: &str,
        index_url: &str,
        rel: &Release,
        art: &Artifact,
    ) -> Result<Staged> {
        let staging = self.paths.modules_dir().join(STAGING_DIR);
        tokio::fs::create_dir_all(&staging).await?;
        let file = staging.join(format!("{id}-{}.tar.gz", rel.version));
        let _ = remove_path(&file);
        let got = self.registry.download(index_url, &art.url, &file).await?;
        if !checksum_eq(&art.sha256, &got) {
            let _ = remove_path(&file);
            return Err(Error::invalid(format!(
                "checksum mismatch for {id} {}: expected {}, got {got}",
                rel.version,
                art.sha256.trim()
            )));
        }
        let fresh = !module_root(&self.paths, id).exists();
        let partial = module_root(&self.paths, id).join(format!("{}.partial", rel.version));
        let _ = remove_path(&partial);
        let (f, p) = (file.clone(), partial.clone());
        let unpacked =
            tokio::task::spawn_blocking(move || oshi_update::archive::extract_tar_gz(&f, &p))
                .await
                .map_err(|e| Error::internal(format!("extract task: {e}")));
        let _ = remove_path(&file);
        let checked = unpacked.and_then(|r| r).and_then(|()| {
            let root = manifest_root(&partial)?;
            let manifest = Manifest::load(&root)?;
            manifest.validate(&self.engine)?;
            if manifest.module.id != id {
                return Err(Error::invalid(format!(
                    "artifact is module `{}`, expected `{id}`",
                    manifest.module.id
                )));
            }
            if manifest.module.version != rel.version {
                return Err(Error::invalid(format!(
                    "artifact is version {}, the store says {}",
                    manifest.module.version, rel.version
                )));
            }
            Ok((root, manifest))
        });
        match checked {
            Ok((root, manifest)) => Ok(Staged {
                root,
                wrapper: Some(partial),
                manifest,
            }),
            Err(e) => {
                self.cleanup_partial(id, &partial, fresh);
                Err(e.context(format!("{id} {}", rel.version)))
            }
        }
    }

    /// Starts a module and waits for it to connect.
    async fn start_checked(
        &self,
        sup: &Supervisor,
        id: &str,
        dir: &Path,
        man: &Manifest,
    ) -> std::result::Result<(), String> {
        sup.start(id, dir, man).await.map_err(|e| e.message)?;
        if !man.has_process() {
            return Ok(());
        }
        let t = self.health_timeout();
        if sup.wait_healthy(id, t).await {
            Ok(())
        } else {
            Err(format!("did not connect within {}s", t.as_secs()))
        }
    }

    /// Moves a staged release into place and switches to it, with health
    /// check and rollback when the module was running.
    async fn commit(
        &self,
        id: &str,
        staged: Staged,
        existing: Option<InstalledModule>,
        source: Source,
    ) -> Result<InstalledModule> {
        let man = staged.manifest.clone();
        let version = man.module.version.clone();
        let link = source.is_link();
        if let Err(e) = check_ui_files(&man, &staged.root) {
            staged.discard();
            return Err(e);
        }
        let missing = man.missing_required(&self.settings_with_env(id, &man)?);
        if let Some(old) = &existing
            && old.enabled
            && !missing.is_empty()
        {
            staged.discard();
            return Err(Error::conflict(format!(
                "{id} {version} adds required settings: {}. Disable it, update, then configure them",
                missing.join(", ")
            )));
        }

        let root = module_root(&self.paths, id);
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(data_dir(&self.paths, id))?;
        let final_dir = if link {
            staged.root.clone()
        } else {
            self.paths.module_dir(id, &version.to_string())
        };
        let mut aside: Option<PathBuf> = None;
        if !link {
            if final_dir.exists() {
                let a = root.join(format!(".{version}.old"));
                remove_path(&a)?;
                std::fs::rename(&final_dir, &a)?;
                aside = Some(a);
            }
            if let Err(e) = std::fs::rename(&staged.root, &final_dir) {
                if let Some(a) = &aside {
                    let _ = std::fs::rename(a, &final_dir);
                }
                staged.discard();
                return Err(e.into());
            }
            staged.discard();
        }
        let now = self.now();
        let sup = self.sup();
        let configure_msg = (!missing.is_empty())
            .then(|| format!("configure required settings: {}", missing.join(", ")));

        let Some(old) = existing else {
            if let Some(a) = &aside {
                let _ = remove_path(a);
            }
            // A second module for a route that is taken stays disabled.
            let clash = self.route_clash(&man);
            let mut st = InstalledModule {
                id: id.to_string(),
                current: version,
                previous: None,
                enabled: missing.is_empty() && clash.is_none(),
                source,
                installed_at: now,
                updated_at: now,
                last_error: configure_msg.or(clash),
                held: None,
            };
            save_state(&self.paths, &st)?;
            tracing::info!(module = id, version = %st.current, "module installed");
            if st.enabled
                && let Some(sup) = sup
                && let Err(msg) = self.start_checked(&sup, id, &final_dir, &man).await
            {
                sup.stop(id).await;
                let msg = format!("{id} {} {msg}; installed but disabled", st.current);
                st.enabled = false;
                st.last_error = Some(msg.clone());
                save_state(&self.paths, &st)?;
                sup.report(id, "failed", Some(&msg));
                return Err(Error::unavailable(msg));
            }
            return Ok(st);
        };

        let old_dir = old.dir(&self.paths);
        // A held module got a release for this core: start it like an
        // enabled one, but there is no old version to fall back to.
        let resume = old.held.is_some() && missing.is_empty();
        if (old.enabled || resume)
            && let Some(sup) = sup
        {
            sup.stop(id).await;
            if let Err(msg) = self.start_checked(&sup, id, &final_dir, &man).await {
                sup.stop(id).await;
                if !link {
                    match &aside {
                        Some(a) => {
                            let _ = remove_path(&final_dir);
                            let _ = std::fs::rename(a, &final_dir);
                        }
                        None if final_dir != old_dir => {
                            let _ = remove_path(&final_dir);
                        }
                        None => {}
                    }
                }
                let restored = if resume {
                    Err(String::new())
                } else if final_dir != old_dir || aside.is_some() {
                    match Manifest::load(&old_dir) {
                        Ok(om) => sup.start(id, &old_dir, &om).await.map_err(|e| e.message),
                        Err(e) => Err(e.message),
                    }
                } else {
                    Err("the old files were replaced in place".to_string())
                };
                let mut st = old.clone();
                let (status, text) = match restored {
                    Ok(()) => (
                        "rolled_back",
                        format!("{id} {version} {msg}; rolled back to {}", old.current),
                    ),
                    Err(_) if resume => (
                        "failed",
                        format!("{id} {version} {msg}; still held for core {}", self.engine),
                    ),
                    Err(e) => (
                        "failed",
                        format!("{id} {version} {msg}; {} did not restart: {e}", old.current),
                    ),
                };
                st.last_error = Some(text.clone());
                save_state(&self.paths, &st)?;
                sup.report(id, status, Some(&text));
                return Err(Error::unavailable(text));
            }
        }

        if let Some(a) = &aside {
            let _ = remove_path(a);
        }
        let mut st = old.clone();
        st.previous = if link || old.source.is_link() {
            None
        } else if old.current != version {
            Some(old.current.clone())
        } else {
            old.previous.clone()
        };
        st.current = version;
        st.source = source;
        st.updated_at = now;
        st.last_error = configure_msg;
        if st.held.take().is_some() {
            // Enabled again unless the new release needs settings first.
            st.enabled = missing.is_empty();
            tracing::info!(module = id, version = %st.current, "held module has a release for this core");
        }
        save_state(&self.paths, &st)?;
        let keep: Vec<Version> = if link {
            Vec::new()
        } else {
            std::iter::once(st.current.clone())
                .chain(st.previous.clone())
                .collect()
        };
        for (v, p) in version_dirs(&self.paths, id) {
            if !keep.contains(&v) {
                let _ = remove_path(&p);
            }
        }
        tracing::info!(module = id, from = %old.current, to = %st.current, "module updated");
        Ok(st)
    }
}

/// A module with `[ui]` must ship its entry file.
fn check_ui_files(man: &Manifest, dir: &Path) -> Result<()> {
    if let Some(ui) = &man.ui
        && !dir.join(ui.entry_path()).is_file()
    {
        return Err(Error::invalid(format!(
            "{}: {} is missing; build the UI first",
            man.module.id, ui.entry
        )));
    }
    // An extension ships every theme and sticker it lists.
    if let Some(x) = &man.extension {
        let files = x
            .themes
            .iter()
            .map(|t| t.css.as_str())
            .chain(x.stickers.iter().map(|s| s.file.as_str()));
        for f in files {
            if !dir.join(f.trim()).is_file() {
                return Err(Error::invalid(format!("{}: {f} is missing", man.module.id)));
            }
        }
    }
    Ok(())
}

/// Finds the directory holding the manifest: the archive root, or its only
/// top-level directory.
fn manifest_root(dir: &Path) -> Result<PathBuf> {
    if dir.join(MANIFEST_FILE).is_file() {
        return Ok(dir.to_path_buf());
    }
    let entries: Vec<_> = std::fs::read_dir(dir)?.flatten().collect();
    if let [only] = entries.as_slice()
        && only.file_type().is_ok_and(|t| t.is_dir())
        && only.path().join(MANIFEST_FILE).is_file()
    {
        return Ok(only.path());
    }
    Err(Error::invalid(format!(
        "archive has no {MANIFEST_FILE} at its root"
    )))
}

fn mask(man: &Manifest, mut v: Value) -> Value {
    if let Value::Object(o) = &mut v {
        for (k, spec) in &man.settings {
            if !spec.secret {
                continue;
            }
            if let Some(val) = o.get_mut(k) {
                let set = match val {
                    Value::Null => false,
                    Value::String(s) => !s.is_empty(),
                    _ => true,
                };
                if set {
                    *val = Value::String(SECRET_MASK.into());
                }
            }
        }
    }
    v
}

fn placeholder(st: &InstalledModule) -> Manifest {
    Manifest {
        module: ModuleMeta {
            id: st.id.clone(),
            name: st.id.clone(),
            version: st.current.clone(),
            kind: ModuleKind::Other,
            description: String::new(),
            engine: semver::VersionReq::STAR,
            platforms: Vec::new(),
            scopes: Vec::new(),
            homepage: None,
        },
        entry: None,
        ui: None,
        extension: None,
        settings: Default::default(),
    }
}
