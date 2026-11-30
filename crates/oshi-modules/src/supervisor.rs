//! Runs module processes and restarts them when they exit.
//!
//! Each module gets a fresh API key, a cleared environment (a short list
//! of system variables, `RUST_LOG`, the manifest's `env`, then the
//! `OSHI_*` variables), its install directory as working directory and
//! stdout/stderr appended to `<logs>/module-<id>.log`. On unix a module
//! runs in its own process group so stopping it also stops its children.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use oshi_core::config::ModulesConfig;
use oshi_core::module::env;
use oshi_core::paths::DataPaths;
use oshi_core::scope::Scope;
use oshi_core::{Error, Result};
use tokio::process::{Child, Command};
use tokio::sync::watch;

use crate::installed::{data_dir, log_path};
use crate::manifest::Manifest;

/// Mints API keys for module processes.
#[async_trait]
pub trait KeyProvider: Send + Sync {
    async fn module_key(&self, module_id: &str, scopes: &[Scope]) -> Result<String>;
}

/// Tells the supervisor whether a module is connected, and receives its
/// status changes.
pub trait HealthProbe: Send + Sync {
    fn is_connected(&self, module_id: &str) -> bool;
    /// Status changes for the UI ("starting","running","crashed","failed","stopped","rolled_back").
    fn report(&self, _module_id: &str, _status: &str, _detail: Option<&str>) {}
}

const MAX_BACKOFF: Duration = Duration::from_secs(300);
const STABLE_UPTIME: Duration = Duration::from_secs(600);
const CRASH_WINDOW: Duration = Duration::from_secs(600);
const MAX_CRASHES: usize = 5;
const STOP_GRACE: Duration = Duration::from_secs(5);
const HEALTH_POLL: Duration = Duration::from_millis(250);

/// Variables passed through from the engine's environment.
const PASS_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "LC_MESSAGES",
    "TZ",
    "TMPDIR",
    "TEMP",
    "TMP",
    "RUST_LOG",
    "RUST_BACKTRACE",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SYSTEMROOT",
    "SystemRoot",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "APPDATA",
    "LOCALAPPDATA",
    "USERPROFILE",
];

/// Process state shared between the watch task and callers.
#[derive(Default)]
struct ProcState {
    alive: AtomicBool,
    exits: AtomicU64,
}

struct Handle {
    stop: watch::Sender<bool>,
    state: Arc<ProcState>,
    task: tokio::task::JoinHandle<()>,
}

struct Shared {
    paths: DataPaths,
    cfg: RwLock<ModulesConfig>,
    api_url: String,
    keys: Arc<dyn KeyProvider>,
    health: Arc<dyn HealthProbe>,
    procs: Mutex<HashMap<String, Handle>>,
    status: Mutex<HashMap<String, String>>,
}

impl Shared {
    /// First restart delay, read on every crash so a saved setting applies.
    fn backoff_base(&self) -> Duration {
        let secs = self.cfg.read().map(|c| c.restart_backoff_secs).unwrap_or(5);
        Duration::from_secs(secs).max(Duration::from_millis(250))
    }

    fn report(&self, id: &str, status: &str, detail: Option<&str>) {
        if let Ok(mut s) = self.status.lock() {
            s.insert(id.to_string(), status.to_string());
        }
        match detail {
            Some(d) => tracing::info!(module = id, status, detail = d, "module status"),
            None => tracing::info!(module = id, status, "module status"),
        }
        self.health.report(id, status, detail);
    }
}

/// Everything needed to (re)spawn one module.
#[derive(Clone)]
struct Launch {
    id: String,
    program: PathBuf,
    args: Vec<String>,
    env: Vec<(String, String)>,
    dir: PathBuf,
    data: PathBuf,
    log: PathBuf,
    scopes: Vec<Scope>,
}

pub struct Supervisor {
    inner: Arc<Shared>,
}

impl Supervisor {
    pub fn new(
        paths: DataPaths,
        cfg: ModulesConfig,
        api_url: String,
        keys: Arc<dyn KeyProvider>,
        health: Arc<dyn HealthProbe>,
    ) -> Self {
        Self {
            inner: Arc::new(Shared {
                paths,
                cfg: RwLock::new(cfg),
                api_url,
                keys,
                health,
                procs: Mutex::new(HashMap::new()),
                status: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Applies saved `modules` settings. Restart delays of running
    /// modules use the new value from their next crash on.
    pub fn set_config(&self, cfg: ModulesConfig) {
        if let Ok(mut c) = self.inner.cfg.write() {
            *c = cfg;
        }
    }

    pub fn config(&self) -> ModulesConfig {
        self.inner.cfg.read().map(|c| c.clone()).unwrap_or_default()
    }

    /// Starts a module from `dir`, replacing a running instance. A module
    /// without `[entry]` has no process: an old one is stopped, nothing starts.
    pub async fn start(&self, id: &str, dir: &Path, manifest: &Manifest) -> Result<()> {
        crate::manifest::check_id(id)?;
        let Some(entry) = &manifest.entry else {
            self.stop(id).await;
            return Ok(());
        };
        self.stop_quiet(id).await;
        let program = resolve_command(dir, &entry.command)?;
        let data = data_dir(&self.inner.paths, id);
        std::fs::create_dir_all(&data)?;
        std::fs::create_dir_all(self.inner.paths.logs_dir())?;
        let launch = Launch {
            id: id.to_string(),
            program,
            args: entry.args.clone(),
            env: entry
                .env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            dir: dir.to_path_buf(),
            data,
            log: log_path(&self.inner.paths, id),
            scopes: manifest.module.granted_scopes(),
        };
        let key = self.inner.keys.module_key(id, &launch.scopes).await?;
        self.inner.report(id, "starting", None);
        let child = match spawn(&launch, &self.inner.api_url, &key) {
            Ok(c) => c,
            Err(e) => {
                self.inner.report(id, "failed", Some(&e.to_string()));
                return Err(e);
            }
        };
        let state = Arc::new(ProcState::default());
        state.alive.store(true, Ordering::SeqCst);
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(watch_loop(
            self.inner.clone(),
            launch,
            key,
            child,
            rx,
            state.clone(),
        ));
        let old = self.inner.procs.lock().ok().and_then(|mut p| {
            p.insert(
                id.to_string(),
                Handle {
                    stop: tx,
                    state,
                    task,
                },
            )
        });
        if let Some(old) = old {
            let _ = old.stop.send(true);
        }
        Ok(())
    }

    /// Waits until the probe reports the module connected. False when the
    /// process exits first, is not running, or `timeout` passes.
    pub async fn wait_healthy(&self, id: &str, timeout: Duration) -> bool {
        let Some(state) = self.proc_state(id) else {
            return false;
        };
        let exits = state.exits.load(Ordering::SeqCst);
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if state.exits.load(Ordering::SeqCst) != exits || !state.alive.load(Ordering::SeqCst) {
                return false;
            }
            if self.inner.health.is_connected(id) {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(HEALTH_POLL).await;
        }
    }

    /// Stops a module: SIGTERM, up to 5 seconds of grace, then kill.
    pub async fn stop(&self, id: &str) {
        if self.stop_quiet(id).await {
            self.inner.report(id, "stopped", None);
        }
    }

    pub async fn stop_all(&self) {
        let ids: Vec<String> = self
            .inner
            .procs
            .lock()
            .map(|p| p.keys().cloned().collect())
            .unwrap_or_default();
        let mut set = tokio::task::JoinSet::new();
        for id in ids {
            let inner = self.inner.clone();
            set.spawn(async move {
                if stop_handle(&inner, &id).await {
                    inner.report(&id, "stopped", None);
                }
            });
        }
        while set.join_next().await.is_some() {}
    }

    /// True while the module's process is alive.
    pub fn is_running(&self, id: &str) -> bool {
        self.proc_state(id)
            .is_some_and(|s| s.alive.load(Ordering::SeqCst))
    }

    /// Last reported status.
    pub fn status(&self, id: &str) -> Option<String> {
        self.inner
            .status
            .lock()
            .ok()
            .and_then(|s| s.get(id).cloned())
    }

    /// Records a status and forwards it to the probe.
    pub fn report(&self, id: &str, status: &str, detail: Option<&str>) {
        self.inner.report(id, status, detail);
    }

    fn proc_state(&self, id: &str) -> Option<Arc<ProcState>> {
        self.inner
            .procs
            .lock()
            .ok()?
            .get(id)
            .map(|h| h.state.clone())
    }

    /// Stops without reporting. True when something was running.
    async fn stop_quiet(&self, id: &str) -> bool {
        stop_handle(&self.inner, id).await
    }
}

async fn stop_handle(inner: &Shared, id: &str) -> bool {
    let handle = inner.procs.lock().ok().and_then(|mut p| p.remove(id));
    let Some(h) = handle else {
        return false;
    };
    let was_alive = h.state.alive.load(Ordering::SeqCst);
    let _ = h.stop.send(true);
    let mut task = h.task;
    if tokio::time::timeout(STOP_GRACE + Duration::from_secs(5), &mut task)
        .await
        .is_err()
    {
        task.abort();
    }
    was_alive
}

/// Resolves the entry command: `<dir>/<command>`, then next to the running
/// executable, then `PATH`.
pub fn resolve_command(dir: &Path, command: &str) -> Result<PathBuf> {
    let cmd = Path::new(command.trim());
    if cmd.as_os_str().is_empty() {
        return Err(Error::invalid("entry.command is empty"));
    }
    if cmd.is_absolute() {
        return if is_executable(cmd) {
            Ok(cmd.to_path_buf())
        } else {
            Err(Error::not_found(format!(
                "module command {} not found",
                cmd.display()
            )))
        };
    }
    let candidates = |base: &Path| -> Vec<PathBuf> {
        let p = base.join(cmd);
        let mut v = vec![p.clone()];
        if !std::env::consts::EXE_SUFFIX.is_empty() {
            let mut s: OsString = p.into_os_string();
            s.push(std::env::consts::EXE_SUFFIX);
            v.push(PathBuf::from(s));
        }
        v
    };
    if let Some(p) = candidates(dir).into_iter().find(|p| is_executable(p)) {
        return Ok(p);
    }
    if cmd.components().count() == 1 {
        if let Some(exe_dir) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            && let Some(p) = candidates(&exe_dir).into_iter().find(|p| is_executable(p))
        {
            return Ok(p);
        }
        if let Some(path) = std::env::var_os("PATH") {
            for d in std::env::split_paths(&path) {
                if let Some(p) = candidates(&d).into_iter().find(|p| is_executable(p)) {
                    return Ok(p);
                }
            }
        }
    }
    Err(Error::not_found(format!(
        "module command `{command}` not found in {}, next to the oshi binary or on PATH",
        dir.display()
    )))
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

fn spawn(l: &Launch, api_url: &str, key: &str) -> Result<Child> {
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&l.log)
        .map_err(|e| Error::from(e).context(l.log.display()))?;
    let _ = writeln!(
        log,
        "--- oshi: starting {} ({}) at {}",
        l.id,
        l.program.display(),
        chrono::Utc::now().to_rfc3339()
    );
    let err_log = log.try_clone()?;
    let mut cmd = Command::new(&l.program);
    cmd.args(&l.args)
        .current_dir(&l.dir)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(err_log))
        .kill_on_drop(true);
    for k in PASS_ENV {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    for (k, v) in &l.env {
        cmd.env(k, v);
    }
    cmd.env(env::API_URL, api_url)
        .env(env::API_KEY, key)
        .env(env::MODULE_ID, &l.id)
        .env(env::DATA_DIR, &l.data);
    #[cfg(unix)]
    cmd.process_group(0);
    cmd.spawn()
        .map_err(|e| Error::unavailable(format!("start {}: {e}", l.program.display())))
}

/// Sends SIGTERM to the process group, waits, then kills.
async fn terminate(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        let sent = signal_group("-TERM", pid).await;
        if sent && tokio::time::timeout(STOP_GRACE, child.wait()).await.is_ok() {
            // Leader exited; kill anything left in its group.
            let _ = signal_group("-KILL", pid).await;
            return;
        }
        let _ = signal_group("-KILL", pid).await;
    }
    let _ = child.kill().await;
}

#[cfg(unix)]
async fn signal_group(sig: &str, pid: u32) -> bool {
    Command::new("kill")
        .arg(sig)
        .arg("--")
        .arg(format!("-{pid}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .is_ok_and(|s| s.success())
}

async fn watch_loop(
    inner: Arc<Shared>,
    launch: Launch,
    mut key: String,
    child: Child,
    mut stop: watch::Receiver<bool>,
    state: Arc<ProcState>,
) {
    let id = launch.id.clone();
    // The delay doubles per crash from the configured base, up to MAX_BACKOFF.
    let mut doublings: u32 = 0;
    let mut crashes: VecDeque<Instant> = VecDeque::new();
    let mut child = Some(child);
    let mut started = Instant::now();
    loop {
        let mut connected = false;
        let detail = match child.as_mut() {
            Some(c) => loop {
                tokio::select! {
                    r = c.wait() => break match r {
                        Ok(s) => format!("exited with {s}"),
                        Err(e) => format!("wait failed: {e}"),
                    },
                    _ = stop.changed() => {
                        terminate(c).await;
                        state.alive.store(false, Ordering::SeqCst);
                        state.exits.fetch_add(1, Ordering::SeqCst);
                        return;
                    }
                    _ = tokio::time::sleep(Duration::from_secs(1)), if !connected => {
                        if inner.health.is_connected(&id) {
                            connected = true;
                            inner.report(&id, "running", None);
                        }
                    }
                }
            },
            None => "could not be started".to_string(),
        };
        child = None;
        state.alive.store(false, Ordering::SeqCst);
        state.exits.fetch_add(1, Ordering::SeqCst);

        let now = Instant::now();
        if now.duration_since(started) >= STABLE_UPTIME {
            doublings = 0;
            crashes.clear();
        }
        crashes.push_back(now);
        while crashes
            .front()
            .is_some_and(|t| now.duration_since(*t) > CRASH_WINDOW)
        {
            crashes.pop_front();
        }
        if crashes.len() >= MAX_CRASHES {
            let msg = format!(
                "{detail}; {} crashes in 10 minutes, not restarting",
                crashes.len()
            );
            inner.report(&id, "failed", Some(&msg));
            return;
        }
        inner.report(&id, "crashed", Some(&detail));

        let backoff = inner
            .backoff_base()
            .saturating_mul(1u32 << doublings.min(16))
            .min(MAX_BACKOFF);
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            _ = stop.changed() => return,
        }
        doublings = doublings.saturating_add(1);

        match inner.keys.module_key(&id, &launch.scopes).await {
            Ok(k) => key = k,
            Err(e) => {
                tracing::warn!(module = %id, error = %e, "new module key failed, reusing the old one")
            }
        }
        inner.report(&id, "starting", None);
        started = Instant::now();
        match spawn(&launch, &inner.api_url, &key) {
            Ok(c) => {
                child = Some(c);
                state.alive.store(true, Ordering::SeqCst);
            }
            Err(e) => tracing::warn!(module = %id, error = %e, "module restart failed"),
        }
    }
}
