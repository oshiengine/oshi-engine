//! Self-update with backup and automatic rollback.
//!
//! Flow: [`Updater::check`] finds a newer GitHub release,
//! [`Updater::download`] fetches and verifies it into `<run>/staged/`,
//! [`Updater::backup`] saves the binary and data, [`Updater::swap_binary`]
//! puts the new binary in place and [`Updater::write_marker`] records a
//! pending update. After the restart the launcher calls [`wait_healthy`];
//! on failure it calls [`Updater::restore`] with the marker's backup.
//!
//! [`archive`] and [`fsutil`] are also used by the module installer.

pub mod archive;
mod backup;
pub mod fsutil;
mod marker;
mod release;
mod updater;

use std::time::Duration;

pub use backup::{BACKUP_MANIFEST, Backup, BackupInfo};
pub use marker::{MarkerState, UpdateMarker};
pub use release::{ReleaseInfo, asset_name, current_target, parse_checksum, parse_tag};
pub use updater::Updater;

/// Polls `GET {url}/health` until its JSON field `version` equals
/// `version` or `timeout` passes.
pub async fn wait_healthy(url: &str, version: &semver::Version, timeout: Duration) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(3))
        .build()
    else {
        return false;
    };
    let health = format!("{}/health", url.trim_end_matches('/'));
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let attempt = async {
            let resp = client.get(&health).send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let v: serde_json::Value = resp.json().await.ok()?;
            let reported = v.get("version")?.as_str()?.to_string();
            Some(reported)
        };
        if let Ok(Some(reported)) = tokio::time::timeout_at(deadline, attempt).await {
            let same = match semver::Version::parse(reported.trim()) {
                Ok(v) => &v == version,
                Err(_) => reported.trim() == version.to_string(),
            };
            if same {
                return true;
            }
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return false;
        }
        tokio::time::sleep((deadline - now).min(Duration::from_millis(500))).await;
    }
}
