//! The engine updater: release check, verified download, backups and the
//! update marker.

use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::Duration;

use oshi_core::config::{UpdateChannel, UpdateConfig};
use oshi_core::paths::DataPaths;
use oshi_core::time::{SharedClock, system_clock};
use oshi_core::{Error, Result};
use semver::Version;

use crate::archive::{self, checksum_eq};
use crate::backup::{self, Backup, BackupInfo};
use crate::marker::{self, UpdateMarker};
use crate::release::{self, GhRelease, ReleaseInfo, asset_name};

/// Largest engine archive accepted.
const MAX_ARCHIVE_BYTES: u64 = 512 << 20;

pub struct Updater {
    cfg: RwLock<UpdateConfig>,
    paths: DataPaths,
    current: Version,
    api_base: String,
    client: reqwest::Client,
    clock: SharedClock,
    /// One download at a time; they share `<run>/staged/`.
    staging: tokio::sync::Mutex<()>,
}

pub(crate) fn http_client(version: &Version) -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(format!("oshi-engine/{version}"))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .build()
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "http client setup failed, using defaults");
            reqwest::Client::new()
        })
}

impl Updater {
    pub fn new(cfg: UpdateConfig, paths: DataPaths, current: Version) -> Self {
        let client = http_client(&current);
        Self {
            cfg: RwLock::new(cfg),
            paths,
            current,
            api_base: "https://api.github.com".into(),
            client,
            clock: system_clock(),
            staging: tokio::sync::Mutex::new(()),
        }
    }

    /// Base URL of the GitHub API. Tests point it at a local server.
    pub fn with_api_base(mut self, base: &str) -> Self {
        self.api_base = base.trim_end_matches('/').to_string();
        self
    }

    /// Clock used for backup names and timestamps.
    pub fn with_clock(mut self, clock: SharedClock) -> Self {
        self.clock = clock;
        self
    }

    pub fn current(&self) -> &Version {
        &self.current
    }

    pub fn config(&self) -> UpdateConfig {
        self.cfg.read().map(|c| c.clone()).unwrap_or_default()
    }

    /// Applies saved `updates` settings; the next check uses them.
    pub fn set_config(&self, cfg: UpdateConfig) {
        if let Ok(mut c) = self.cfg.write() {
            *c = cfg;
        }
    }

    pub fn paths(&self) -> &DataPaths {
        &self.paths
    }

    /// Newest installable release above the running version, if any.
    /// Drafts are skipped; prereleases only on the beta channel.
    pub async fn check(&self) -> Result<Option<ReleaseInfo>> {
        let cfg = self.config();
        let repo = cfg.github_repo.trim();
        let valid = repo.split('/').count() == 2
            && repo.split('/').all(|p| {
                !p.is_empty()
                    && p.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
            });
        if !valid {
            return Err(Error::config(format!(
                "updates.github_repo `{repo}` is not `owner/name`"
            )));
        }
        let url = format!("{}/repos/{repo}/releases?per_page=50", self.api_base);
        let resp = self
            .client
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| Error::unavailable(format!("GET {url}: {e}")))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(Error::unavailable(format!("GET {url}: HTTP {status}")));
        }
        let body = resp
            .bytes()
            .await
            .map_err(|e| Error::unavailable(format!("GET {url}: {e}")))?;
        let releases: Vec<GhRelease> = serde_json::from_slice(&body)
            .map_err(|e| Error::backend(format!("release list: {e}")))?;
        let allow_pre = cfg.channel == UpdateChannel::Beta;
        Ok(release::pick(releases, &self.current, allow_pre))
    }

    /// Downloads and verifies a release into `<run>/staged/` and returns
    /// the path of the new binary. A checksum is required. The binary must
    /// print the release version for `--version`.
    pub async fn download(&self, rel: &ReleaseInfo) -> Result<PathBuf> {
        let _one = self.staging.lock().await;
        let staged = self.paths.run_dir().join("staged");
        if staged.exists() {
            tokio::fs::remove_dir_all(&staged).await?;
        }
        tokio::fs::create_dir_all(&staged).await?;

        let sum_url = rel.checksum_url.as_deref().ok_or_else(|| {
            Error::invalid(format!(
                "release {} has no checksum, not installing it",
                rel.version
            ))
        })?;
        let name = asset_name();
        let sums = archive::fetch_text(&self.client, sum_url, 1 << 20).await?;
        let single = sum_url.to_ascii_lowercase().ends_with(".sha256");
        let expected = release::parse_checksum(&sums, &name, single)
            .ok_or_else(|| Error::invalid(format!("no checksum for {name} in {sum_url}")))?;

        let file = staged.join(&name);
        let got = archive::download(&self.client, &rel.asset_url, &file, MAX_ARCHIVE_BYTES).await?;
        if !checksum_eq(&expected, &got) {
            let _ = tokio::fs::remove_file(&file).await;
            return Err(Error::invalid(format!(
                "checksum mismatch for {name}: expected {expected}, got {got}"
            )));
        }

        let out = staged.join("release");
        let (f2, o2) = (file.clone(), out.clone());
        tokio::task::spawn_blocking(move || archive::extract_tar_gz(&f2, &o2))
            .await
            .map_err(|e| Error::internal(format!("extract task: {e}")))??;
        let _ = tokio::fs::remove_file(&file).await;

        let bin = find_binary(&out, 3)
            .ok_or_else(|| Error::invalid(format!("{name} does not contain an `oshi` binary")))?;
        crate::fsutil::set_mode(&bin, 0o755)?;

        let run = tokio::process::Command::new(&bin)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(Duration::from_secs(10), run)
            .await
            .map_err(|_| Error::timeout("staged binary did not answer `--version` within 10s"))?
            .map_err(|e| Error::invalid(format!("staged binary does not run: {e}")))?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if !text.contains(&rel.version.to_string()) {
            return Err(Error::invalid(format!(
                "staged binary reports `{}`, expected {}",
                text.trim(),
                rel.version
            )));
        }
        tracing::info!(version = %rel.version, path = %bin.display(), "update staged");
        Ok(bin)
    }

    /// Copies the binary, database, config, character, memory, prompts and
    /// module state into a new backup directory. Pass a database snapshot
    /// taken with the SQLite backup API when the engine is running.
    pub fn backup(&self, label: &str, exe: &Path, db_snapshot: Option<&Path>) -> Result<Backup> {
        backup::create(
            &self.paths,
            &self.current,
            self.clock.now(),
            label,
            exe,
            db_snapshot,
        )
    }

    /// Backups, newest first.
    pub fn list_backups(&self) -> Result<Vec<BackupInfo>> {
        backup::list(&self.paths)
    }

    /// Keeps the newest `keep` backups. The backup named by a pending
    /// update marker is never removed.
    pub fn prune(&self, keep: usize) -> Result<()> {
        let pending = self
            .read_marker()
            .filter(|m| m.state == marker::MarkerState::Pending)
            .map(|m| m.backup);
        backup::prune(&self.paths, keep, pending.as_deref())
    }

    /// Puts back the binary at `exe` and the data saved in `backup`.
    /// Stop the engine first.
    pub fn restore(&self, backup: &Path, exe: &Path) -> Result<()> {
        backup::restore(&self.paths, backup, exe)
    }

    /// Replaces the running executable with `staged`.
    pub fn swap_binary(&self, staged: &Path) -> Result<()> {
        if !staged.is_file() {
            return Err(Error::not_found(format!(
                "{} does not exist",
                staged.display()
            )));
        }
        self_replace::self_replace(staged)
            .map_err(|e| Error::backend(format!("replace binary: {e}")))
    }

    pub fn read_marker(&self) -> Option<UpdateMarker> {
        marker::read(&self.paths.update_marker())
    }

    pub fn write_marker(&self, m: &UpdateMarker) -> Result<()> {
        marker::write(&self.paths.update_marker(), m)
    }

    pub fn clear_marker(&self) -> Result<()> {
        marker::clear(&self.paths.update_marker())
    }
}

/// Looks for `oshi` / `oshi.exe` up to `depth` directories deep.
fn find_binary(dir: &Path, depth: usize) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["oshi.exe", "oshi"]
    } else {
        &["oshi", "oshi.exe"]
    };
    for n in names {
        let p = dir.join(n);
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
            return Some(p);
        }
    }
    if depth == 0 {
        return None;
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    subdirs.sort();
    subdirs.into_iter().find_map(|d| find_binary(&d, depth - 1))
}
