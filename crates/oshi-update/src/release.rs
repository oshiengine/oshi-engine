//! Engine releases published on GitHub.

use chrono::{DateTime, Utc};
use semver::Version;
use serde::{Deserialize, Serialize};

/// A release that can be installed on this machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub version: Version,
    pub tag: String,
    pub published_at: Option<DateTime<Utc>>,
    pub notes: String,
    /// Download URL of `oshi-<target>.tar.gz`.
    pub asset_url: String,
    /// `oshi-<target>.tar.gz.sha256` or `SHA256SUMS`.
    pub checksum_url: Option<String>,
    pub prerelease: bool,
}

/// Build target in the form `<arch>-<os>`, e.g. `x86_64-linux`.
pub fn current_target() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

/// Name of the release asset for this machine.
pub fn asset_name() -> String {
    format!("oshi-{}.tar.gz", current_target())
}

#[derive(Debug, Deserialize)]
pub(crate) struct GhRelease {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub published_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct GhAsset {
    pub name: String,
    pub browser_download_url: String,
}

/// `v1.2.3` or `1.2.3`.
pub fn parse_tag(tag: &str) -> Option<Version> {
    let t = tag.trim();
    let t = t
        .strip_prefix('v')
        .or_else(|| t.strip_prefix('V'))
        .unwrap_or(t);
    Version::parse(t).ok()
}

/// Newest release above `current` that ships an asset for this target.
pub(crate) fn pick(
    releases: Vec<GhRelease>,
    current: &Version,
    allow_pre: bool,
) -> Option<ReleaseInfo> {
    let asset = asset_name();
    let sum_name = format!("{asset}.sha256");
    let mut best: Option<ReleaseInfo> = None;
    for r in releases {
        if r.draft {
            continue;
        }
        let Some(version) = parse_tag(&r.tag_name) else {
            continue;
        };
        let pre = r.prerelease || !version.pre.is_empty();
        if pre && !allow_pre {
            continue;
        }
        if &version <= current {
            continue;
        }
        if best.as_ref().is_some_and(|b| b.version >= version) {
            continue;
        }
        let Some(a) = r.assets.iter().find(|a| a.name == asset) else {
            continue;
        };
        let checksum_url = r
            .assets
            .iter()
            .find(|a| a.name == sum_name)
            .or_else(|| r.assets.iter().find(|a| a.name == "SHA256SUMS"))
            .map(|a| a.browser_download_url.clone());
        best = Some(ReleaseInfo {
            version,
            tag: r.tag_name.clone(),
            published_at: r.published_at,
            notes: r.body.unwrap_or_default(),
            asset_url: a.browser_download_url.clone(),
            checksum_url,
            prerelease: pre,
        });
    }
    best
}

/// Finds the digest for `file_name` in a checksum file. Accepts
/// `<hex>  <name>` lines (sha256sum format, `*name` for binary mode). With
/// `single_file` (a `.sha256` file made for one asset) the only digest in
/// the file is used whatever name follows it.
pub fn parse_checksum(text: &str, file_name: &str, single_file: bool) -> Option<String> {
    let mut hashes: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        if !crate::archive::is_sha256_hex(hash) {
            continue;
        }
        let hash = hash.to_ascii_lowercase();
        if let Some(name) = parts.next() {
            let name = name.trim_start_matches('*').trim_start_matches("./");
            let base = name.rsplit('/').next().unwrap_or(name);
            if base == file_name {
                return Some(hash);
            }
        }
        hashes.push(hash);
    }
    if single_file && hashes.len() == 1 {
        hashes.pop()
    } else {
        None
    }
}
