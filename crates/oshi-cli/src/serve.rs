//! `oshi serve` and the engine daemon.
//!
//! `serve` is a small launcher: it starts `oshi daemon` as a child and
//! keeps it running. After an update the daemon exits with
//! [`RESTART_CODE`]; the launcher starts the new binary and waits for it
//! to report healthy. If it does not, the launcher restores the backup
//! taken before the update (binary and data) and starts the old version
//! again. The launcher itself is old code in memory, so a broken new
//! binary cannot break the rollback.
//!
//! The daemon also exits with [`RESTART_CODE`] when the env file changes,
//! so the new values are read on the next start.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use async_trait::async_trait;
use oshi_api::ApiState;
use oshi_core::config::EngineConfig;
use oshi_core::env::{ENV_FILE_VAR, LayeredConfig};
use oshi_core::paths::DataPaths;
use oshi_core::scope::{AccessLevel, Scope};
use oshi_modules::{HealthProbe, KeyProvider, ModuleManager, Supervisor};
use oshi_runtime::Engine;
use oshi_update::{MarkerState, Updater};

use crate::logging::Logging;

/// Exit code the daemon uses to ask the launcher for a restart.
pub const RESTART_CODE: u8 = 42;

/// Modules to install from the bundled store, comma separated, or `all`.
const INSTALL_MODULES_VAR: &str = "OSHI_INSTALL_MODULES";
/// Store index shipped next to the binary, e.g. in the Docker image.
const BUNDLED_STORE_VAR: &str = "OSHI_BUNDLED_STORE";
/// Writable directory the launcher runs the engine binary from, so core
/// updates work when the shipped binary is read-only (Docker).
pub const CORE_DIR_VAR: &str = "OSHI_CORE_DIR";

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = term => {}
    }
}

/// Env file the daemon watches: `OSHI_ENV_FILE` from the process, else `<data>/.env`.
fn env_file(paths: &DataPaths) -> PathBuf {
    oshi_core::env::env_file_path(paths, std::env::var(ENV_FILE_VAR).ok().as_deref())
}

/// Resolves once the env file changed (created, edited or removed) and
/// stayed the same for one more check, so a half-written file is not read.
async fn env_file_changed(path: PathBuf, start: Option<u64>) {
    let mut tick = tokio::time::interval(Duration::from_secs(3));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut seen = start;
    loop {
        tick.tick().await;
        let now = oshi_core::env::file_fingerprint(&path);
        if now != start && now == seen {
            return;
        }
        seen = now;
    }
}

/// Logs `OSHI_*` variables that are not settings.
fn log_env_warnings(layers: &LayeredConfig) {
    for w in layers.env().warnings() {
        let msg = match &w.path {
            Some(p) => oshi_i18n::ta("cli-env-unknown-path", &[("var", &w.var), ("path", p)]),
            None => oshi_i18n::ta("cli-env-unknown", &[("var", &w.var)]),
        };
        tracing::warn!("{msg}");
    }
}

/// Mints a fresh key for a module on every start and revokes older ones.
struct DbKeys {
    engine: Engine,
}

#[async_trait]
impl KeyProvider for DbKeys {
    async fn module_key(&self, module_id: &str, scopes: &[Scope]) -> oshi_core::Result<String> {
        let id = module_id.to_string();
        let allowed = AccessLevel::Module.default_scopes();
        let scopes: Vec<Scope> = scopes
            .iter()
            .copied()
            .filter(|s| allowed.contains(s))
            .collect();
        let now = self.engine.now();
        self.engine
            .db()
            .call(move |c| {
                for old in oshi_store::keys::for_module(c, &id)? {
                    oshi_store::keys::revoke(c, &old.id, now)?;
                }
                let mut req = oshi_auth::NewKey::new(format!("module {id}"), AccessLevel::Module);
                req.module_id = Some(id.clone());
                req.scopes = if scopes.is_empty() {
                    None
                } else {
                    Some(scopes)
                };
                Ok(oshi_auth::issue(c, req, now)?.token)
            })
            .await
    }
}

/// A module counts as healthy once it said hello.
struct EngineHealth {
    engine: Engine,
}

impl HealthProbe for EngineHealth {
    fn is_connected(&self, module_id: &str) -> bool {
        self.engine
            .modules()
            .iter()
            .any(|m| m.hello.module_id == module_id)
    }

    fn report(&self, module_id: &str, status: &str, detail: Option<&str>) {
        // A hello from the previous process must not count for the new one,
        // or a broken update would look healthy.
        if matches!(status, "starting" | "stopped" | "crashed" | "failed") {
            self.engine.unregister_module(module_id);
        }
        self.engine.events().publish(
            oshi_core::event::Audience::Admin,
            oshi_core::event::EngineEvent::ModuleStatus {
                module_id: module_id.to_string(),
                status: status.to_string(),
                detail: detail.map(str::to_string),
            },
        );
    }
}

pub async fn daemon(paths: &DataPaths) -> anyhow::Result<u8> {
    let env_path = env_file(paths);
    // Taken before reading, so an edit during start still counts.
    let env_print = oshi_core::env::file_fingerprint(&env_path);
    let layers = LayeredConfig::load(paths).context("load oshi.toml and env")?;
    let cfg = layers.effective().clone();
    let layers_env = layers.env().vars().clone();
    let logging = Logging::init(paths, &cfg.logging, layers.env().vars());
    log_env_warnings(&layers);
    let engine =
        Engine::start_layered(paths.clone(), layers, oshi_core::time::system_clock()).await?;
    tokio::spawn(crate::logging::follow(
        logging.clone(),
        engine.subscribe_config(),
    ));
    let version: semver::Version = oshi_core::ENGINE_VERSION.parse()?;
    let modules = Arc::new(ModuleManager::open(
        paths,
        cfg.modules.clone(),
        version.clone(),
    )?);
    modules.set_env(layers_env.clone());
    let bind: SocketAddr = cfg.server.bind.parse().context("server.bind")?;
    let api_url = format!("http://{bind}");
    let supervisor = Arc::new(Supervisor::new(
        paths.clone(),
        cfg.modules.clone(),
        api_url,
        Arc::new(DbKeys {
            engine: engine.clone(),
        }),
        Arc::new(EngineHealth {
            engine: engine.clone(),
        }),
    ));
    modules.attach_supervisor(supervisor);
    let updater = Arc::new(Updater::new(cfg.updates.clone(), paths.clone(), version));
    let state = ApiState::new(engine.clone(), modules.clone(), updater.clone());
    let restart = state.restart.clone();

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(oshi_api::serve(state.clone(), bind, async move {
        let _ = stop_rx.await;
    }));
    tracing::info!(
        "{}",
        oshi_i18n::ta("cli-serve-listening", &[("addr", &bind.to_string())])
    );
    modules.start_enabled().await;
    install_bundled(&modules, &layers_env).await;
    // On a fresh instance the owner opens the settings UI with this code.
    if let Err(e) = oshi_api::prepare_setup(&state).await {
        tracing::warn!(error = %e, "could not create the setup code");
    }

    // Live `modules` and `updates` settings, and the update checks.
    tokio::spawn(follow_config(
        engine.subscribe_config(),
        modules.clone(),
        updater.clone(),
    ));
    let auto = tokio::spawn(auto_updates(state.clone(), engine.subscribe_config()));
    let code = tokio::select! {
        _ = shutdown_signal() => 0,
        _ = restart.notified() => RESTART_CODE,
        _ = env_file_changed(env_path.clone(), env_print) => {
            tracing::info!(
                "{}",
                oshi_i18n::ta("cli-serve-env-changed", &[("path", &env_path.display().to_string())])
            );
            RESTART_CODE
        }
        r = server_died(&server) => { tracing::error!("api server stopped: {r}"); 1 }
    };
    tracing::info!("{}", oshi_i18n::t("cli-serve-stopping"));
    auto.abort();
    modules.stop_all().await;
    engine.shutdown().await;
    let _ = stop_tx.send(());
    let _ = tokio::time::timeout(Duration::from_secs(5), server).await;
    logging.flush();
    Ok(code)
}

/// Installs the modules named in `OSHI_INSTALL_MODULES` from the store in
/// `OSHI_BUNDLED_STORE` (the Docker image has one). Each one once.
async fn install_bundled(modules: &ModuleManager, env: &oshi_core::env::EnvVars) {
    let (Some(index), Some(list)) = (env.get(BUNDLED_STORE_VAR), env.get(INSTALL_MODULES_VAR))
    else {
        return;
    };
    let wanted: Vec<String> = list
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if wanted.is_empty() || index.trim().is_empty() {
        return;
    }
    for (id, r) in modules.install_bundled(index.trim(), &wanted).await {
        match r {
            Ok(m) => tracing::info!(
                "{}",
                oshi_i18n::ta(
                    "cli-serve-bundled-installed",
                    &[("module", &id), ("version", &m.current.to_string())]
                )
            ),
            Err(e) => tracing::warn!(
                "{}",
                oshi_i18n::ta(
                    "cli-serve-bundled-failed",
                    &[("module", &id), ("error", &e.to_string())]
                )
            ),
        }
    }
}

async fn server_died(h: &tokio::task::JoinHandle<oshi_core::Result<()>>) -> String {
    loop {
        if h.is_finished() {
            return "exited".into();
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Pushes each saved `modules` and `updates` section to the module
/// manager (which passes it to its supervisor) and the updater.
async fn follow_config(
    mut rx: tokio::sync::watch::Receiver<EngineConfig>,
    modules: Arc<ModuleManager>,
    updater: Arc<Updater>,
) {
    while rx.changed().await.is_ok() {
        let cfg = rx.borrow_and_update().clone();
        modules.set_config(cfg.modules);
        updater.set_config(cfg.updates);
    }
}

/// First periodic check after start.
const FIRST_CHECK: Duration = Duration::from_secs(300);

fn check_interval(cfg: &EngineConfig) -> Duration {
    Duration::from_secs(cfg.updates.check_interval_hours.max(1) * 3600)
}

fn log_module_updates(results: Vec<(String, oshi_core::Result<Option<semver::Version>>)>) {
    for (id, r) in results {
        match r {
            Ok(Some(v)) => tracing::info!(module = %id, version = %v, "module updated"),
            Ok(None) => {}
            Err(e) => tracing::warn!(module = %id, error = %e, "module update failed"),
        }
    }
}

/// Periodic update checks for modules and the engine. The config is read
/// again for every check, and a saved config moves the next check to
/// the new interval at once.
async fn auto_updates(state: ApiState, mut cfg_rx: tokio::sync::watch::Receiver<EngineConfig>) {
    // Modules held by a core update get their first check right away.
    if state.engine.config().modules.auto_update && !state.modules.held_ids().is_empty() {
        log_module_updates(state.modules.update_held().await);
    }
    let mut last: Option<tokio::time::Instant> = None;
    let mut due = tokio::time::Instant::now() + FIRST_CHECK;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(due) => {}
            changed = cfg_rx.changed() => {
                if changed.is_err() {
                    return;
                }
                if let Some(at) = last {
                    due = at + check_interval(&state.engine.config());
                }
                continue;
            }
        }
        let cfg = state.engine.config();
        let now = tokio::time::Instant::now();
        last = Some(now);
        due = now + check_interval(&cfg);
        if update_round(&state, &cfg).await {
            return;
        }
    }
}

/// One round of checks. True when an engine update was installed and
/// the restart was requested.
async fn update_round(state: &ApiState, cfg: &EngineConfig) -> bool {
    if cfg.modules.auto_update {
        log_module_updates(state.modules.update_all().await);
    }
    let rel = match state.updater.check().await {
        Ok(Some(rel)) => rel,
        Ok(None) => return false,
        Err(e) => {
            tracing::debug!(error = %e, "update check failed");
            return false;
        }
    };
    if !cfg.updates.auto {
        tracing::info!(version = %rel.version, "engine update available");
        return false;
    }
    // Core auto-update waits until every enabled module can follow.
    let waiting = state
        .modules
        .check_core(&rel.version)
        .await
        .auto_waits_for(cfg.modules.auto_update);
    if !waiting.is_empty() {
        tracing::info!(
            version = %rel.version,
            modules = %waiting.join(", "),
            "engine update waits for modules without a release for it"
        );
        state.engine.events().publish(
            oshi_core::event::Audience::Admin,
            oshi_core::event::EngineEvent::UpdateStatus {
                component: "engine".into(),
                status: "waiting".into(),
                detail: Some(format!("{}: {}", rel.version, waiting.join(", "))),
            },
        );
        return false;
    }
    tracing::info!(version = %rel.version, "installing engine update");
    match oshi_api::apply_update(state, &rel, &[]).await {
        Ok(()) => {
            state.restart.notify_one();
            true
        }
        Err(e) => {
            tracing::warn!(error = %e, "engine update failed");
            false
        }
    }
}

/// Version an engine binary reports for `--version`.
async fn binary_version(bin: &std::path::Path) -> Option<semver::Version> {
    let run = tokio::process::Command::new(bin)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace().last()?.parse().ok()
}

/// With `OSHI_CORE_DIR` the engine runs from `<dir>/oshi`, which core
/// updates can replace, while the shipped binary may be read-only. The
/// newer of the two wins: a newer shipped binary (a pulled image) is
/// copied in after a backup, and the usual health check and rollback
/// follow. A version that was rolled back before is not tried again.
async fn prepare_core(
    paths: &DataPaths,
    cfg: &EngineConfig,
    shipped: &std::path::Path,
    dir: &std::path::Path,
) -> anyhow::Result<PathBuf> {
    let target = dir.join("oshi");
    let shipped_v: semver::Version = oshi_core::ENGINE_VERSION.parse()?;
    let install = |from: &std::path::Path| -> anyhow::Result<()> {
        oshi_update::fsutil::copy_file_atomic(from, &target)?;
        oshi_update::fsutil::set_mode(&target, 0o755)?;
        Ok(())
    };
    let current = if target.is_file() {
        binary_version(&target).await
    } else {
        None
    };
    let Some(current) = current else {
        // First start, or a broken copy: nothing to roll back to.
        install(shipped)?;
        return Ok(target);
    };
    if shipped_v <= current {
        return Ok(target);
    }
    let updater = Updater::new(cfg.updates.clone(), paths.clone(), current.clone());
    match updater.read_marker() {
        Some(m) if m.state == MarkerState::Pending => return Ok(target),
        Some(m) if m.state == MarkerState::RolledBack && m.to == shipped_v => {
            eprintln!(
                "{}",
                oshi_i18n::ta(
                    "cli-serve-core-skipped",
                    &[
                        ("version", &shipped_v.to_string()),
                        ("current", &current.to_string())
                    ]
                )
            );
            return Ok(target);
        }
        _ => {}
    }
    let backup = updater.backup("pre-update", &target, None)?;
    updater.write_marker(&oshi_update::UpdateMarker::pending(
        current.clone(),
        shipped_v.clone(),
        backup.path,
        chrono::Utc::now(),
    ))?;
    install(shipped)?;
    eprintln!(
        "{}",
        oshi_i18n::ta(
            "cli-serve-core-from-image",
            &[
                ("from", &current.to_string()),
                ("to", &shipped_v.to_string())
            ]
        )
    );
    Ok(target)
}

/// `OSHI_CORE_DIR`, when set: where the launcher runs the engine from.
pub fn core_dir() -> Option<PathBuf> {
    std::env::var_os(CORE_DIR_VAR)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

pub async fn launcher(paths: &DataPaths) -> anyhow::Result<u8> {
    let shipped = std::env::current_exe()?;
    let core_dir = core_dir();
    let version: semver::Version = oshi_core::ENGINE_VERSION.parse()?;
    let mut last_good: Option<EngineConfig> = None;
    let mut crashes: VecDeque<Instant> = VecDeque::new();
    loop {
        // Read again on every start: the env file, a save or a restore may
        // have changed the bind address or the update settings.
        let cfg = match EngineConfig::load_effective(paths) {
            Ok(c) => c,
            Err(e) => match &last_good {
                Some(c) => {
                    eprintln!(
                        "{}",
                        oshi_i18n::ta("cli-serve-config-error", &[("error", &e.to_string())])
                    );
                    c.clone()
                }
                None => return Err(anyhow::Error::new(e).context("load oshi.toml and env")),
            },
        };
        last_good = Some(cfg.clone());
        let exe = match &core_dir {
            Some(dir) => prepare_core(paths, &cfg, &shipped, dir).await?,
            None => shipped.clone(),
        };
        let updater = Updater::new(cfg.updates.clone(), paths.clone(), version.clone());
        let url = format!("http://{}", cfg.server.bind);
        let mut child = tokio::process::Command::new(&exe)
            .arg("daemon")
            .arg("--home")
            .arg(&paths.root)
            .kill_on_drop(true)
            .spawn()
            .context("start engine process")?;

        if let Some(mut marker) = updater
            .read_marker()
            .filter(|m| m.state == MarkerState::Pending)
        {
            let timeout = Duration::from_secs(cfg.updates.health_timeout_secs.max(10));
            let healthy = tokio::select! {
                ok = oshi_update::wait_healthy(&url, &marker.to, timeout) => ok,
                _ = child.wait() => false,
            };
            if healthy {
                marker.state = MarkerState::Committed;
                updater.clear_marker()?;
                updater.prune(cfg.updates.keep_backups)?;
                eprintln!(
                    "{}",
                    oshi_i18n::ta(
                        "cli-serve-update-healthy",
                        &[("version", &marker.to.to_string())]
                    )
                );
            } else {
                eprintln!(
                    "{}",
                    oshi_i18n::ta(
                        "cli-serve-update-failed",
                        &[
                            ("to", &marker.to.to_string()),
                            ("from", &marker.from.to_string())
                        ]
                    )
                );
                let _ = child.kill().await;
                let _ = child.wait().await;
                updater.restore(&marker.backup, &exe)?;
                marker.state = MarkerState::RolledBack;
                updater.write_marker(&marker)?;
                println!(
                    "{}",
                    oshi_i18n::ta(
                        "cli-update-rolled-back",
                        &[("version", &marker.from.to_string())]
                    )
                );
                continue;
            }
        }

        let status = tokio::select! {
            s = child.wait() => s?,
            _ = shutdown_signal() => {
                // The daemon got the same signal; give it time to save state.
                match tokio::time::timeout(Duration::from_secs(20), child.wait()).await {
                    Ok(s) => s?,
                    Err(_) => { let _ = child.kill().await; return Ok(0); }
                }
            }
        };
        match status.code() {
            Some(0) => return Ok(0),
            Some(c) if c == RESTART_CODE as i32 => continue,
            other => {
                let now = Instant::now();
                crashes.push_back(now);
                while crashes
                    .front()
                    .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(600))
                {
                    crashes.pop_front();
                }
                if crashes.len() >= 5 {
                    eprintln!(
                        "{}",
                        oshi_i18n::ta(
                            "cli-serve-crash-loop",
                            &[("count", &crashes.len().to_string())]
                        )
                    );
                    return Ok(1);
                }
                eprintln!(
                    "{}",
                    oshi_i18n::ta(
                        "cli-serve-engine-exited",
                        &[("code", &format!("{other:?}"))]
                    )
                );
                tokio::time::sleep(Duration::from_secs(2u64.pow(crashes.len() as u32))).await;
            }
        }
    }
}
