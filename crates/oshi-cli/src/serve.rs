//! `oshi serve` and the engine daemon.
//!
//! `serve` is a small launcher: it starts `oshi daemon` as a child and
//! keeps it running. After an update the daemon exits with
//! [`RESTART_CODE`]; the launcher starts the new binary and waits for it
//! to report healthy. If it does not, the launcher restores the backup
//! taken before the update (binary and data) and starts the old version
//! again. The launcher itself is old code in memory, so a broken new
//! binary cannot break the rollback.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use async_trait::async_trait;
use oshi_api::ApiState;
use oshi_core::config::EngineConfig;
use oshi_core::paths::DataPaths;
use oshi_core::scope::{AccessLevel, Scope};
use oshi_modules::{HealthProbe, KeyProvider, ModuleManager, Supervisor};
use oshi_runtime::Engine;
use oshi_update::{MarkerState, Updater};

/// Exit code the daemon uses to ask the launcher for a restart.
pub const RESTART_CODE: u8 = 42;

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

fn init_logging(
    paths: &DataPaths,
    cfg: &EngineConfig,
) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    use tracing_subscriber::{EnvFilter, fmt};
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(&cfg.logging.level));
    let stdout = fmt::layer().with_target(false);
    if cfg.logging.file {
        let appender = tracing_appender::rolling::daily(paths.logs_dir(), "oshi.log");
        let (writer, guard) = tracing_appender::non_blocking(appender);
        let file = fmt::layer().with_ansi(false).with_writer(writer);
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(stdout)
            .with(file)
            .try_init();
        Some(guard)
    } else {
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(stdout)
            .try_init();
        None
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
    let cfg = EngineConfig::load(&paths.config_file())
        .context("load oshi.toml (run `oshi init` first)")?;
    let _log = init_logging(paths, &cfg);
    let engine = Engine::start(paths.clone(), cfg.clone(), oshi_core::time::system_clock()).await?;
    let version: semver::Version = oshi_core::ENGINE_VERSION.parse()?;
    let modules = Arc::new(ModuleManager::open(
        paths,
        cfg.modules.clone(),
        version.clone(),
    )?);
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

    let auto = tokio::spawn(auto_updates(state.clone(), cfg.clone()));
    let code = tokio::select! {
        _ = shutdown_signal() => 0,
        _ = restart.notified() => RESTART_CODE,
        r = server_died(&server) => { tracing::error!("api server stopped: {r}"); 1 }
    };
    tracing::info!("{}", oshi_i18n::t("cli-serve-stopping"));
    auto.abort();
    modules.stop_all().await;
    engine.shutdown().await;
    let _ = stop_tx.send(());
    let _ = tokio::time::timeout(Duration::from_secs(5), server).await;
    Ok(code)
}

async fn server_died(h: &tokio::task::JoinHandle<oshi_core::Result<()>>) -> String {
    loop {
        if h.is_finished() {
            return "exited".into();
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Periodic update checks for the engine and modules.
async fn auto_updates(state: ApiState, cfg: EngineConfig) {
    // First check a few minutes after start, then on the configured interval.
    let mut wait = Duration::from_secs(300);
    loop {
        tokio::time::sleep(wait).await;
        wait = Duration::from_secs(cfg.updates.check_interval_hours.max(1) * 3600);
        if cfg.modules.auto_update {
            for (id, r) in state.modules.update_all().await {
                match r {
                    Ok(Some(v)) => tracing::info!(module = %id, version = %v, "module updated"),
                    Ok(None) => {}
                    Err(e) => tracing::warn!(module = %id, error = %e, "module update failed"),
                }
            }
        }
        match state.updater.check().await {
            Ok(Some(rel)) if cfg.updates.auto => {
                tracing::info!(version = %rel.version, "installing engine update");
                match oshi_api::apply_update(&state, &rel).await {
                    Ok(()) => {
                        state.restart.notify_one();
                        return;
                    }
                    Err(e) => tracing::warn!(error = %e, "engine update failed"),
                }
            }
            Ok(Some(rel)) => tracing::info!(version = %rel.version, "engine update available"),
            Ok(None) => {}
            Err(e) => tracing::debug!(error = %e, "update check failed"),
        }
    }
}

pub async fn launcher(paths: &DataPaths) -> anyhow::Result<u8> {
    let exe = std::env::current_exe()?;
    let cfg = EngineConfig::load(&paths.config_file())
        .context("load oshi.toml (run `oshi init` first)")?;
    let version: semver::Version = oshi_core::ENGINE_VERSION.parse()?;
    let updater = Updater::new(cfg.updates.clone(), paths.clone(), version);
    let url = format!("http://{}", cfg.server.bind);
    let mut crashes: VecDeque<Instant> = VecDeque::new();
    loop {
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
                eprintln!("update to {} is healthy", marker.to);
            } else {
                eprintln!(
                    "update to {} failed its health check, restoring {}",
                    marker.to, marker.from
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
                        "engine crashed {} times in 10 minutes, giving up",
                        crashes.len()
                    );
                    return Ok(1);
                }
                eprintln!("engine exited ({other:?}), restarting");
                tokio::time::sleep(Duration::from_secs(2u64.pow(crashes.len() as u32))).await;
            }
        }
    }
}
