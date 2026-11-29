//! The module store: a JSON index listing modules, releases and artifacts.
//! The index may live on a web server, in a `file://` URL or at a plain
//! local path, for offline or self-hosted stores.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use oshi_core::{Error, Result};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::manifest::{ModuleKind, engine_matches};

/// Index format version this engine reads.
pub const INDEX_VERSION: u32 = 1;
/// How long a fetched remote index is reused.
pub const CACHE_TTL: Duration = Duration::from_secs(600);
/// Target that matches every machine (script modules).
pub const ANY_TARGET: &str = "any";

const MAX_INDEX_BYTES: usize = 8 << 20;
const MAX_ARTIFACT_BYTES: u64 = 1 << 30;

/// Build target in the form `<arch>-<os>`, e.g. `x86_64-linux`.
pub fn current_target() -> String {
    oshi_update::current_target()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Index {
    pub version: u32,
    #[serde(default)]
    pub modules: Vec<StoreModule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreModule {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: ModuleKind,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(default)]
    pub releases: Vec<Release>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    pub version: Version,
    #[serde(default = "any_version")]
    pub engine: VersionReq,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    /// `<arch>-<os>` or `any`.
    pub target: String,
    /// Absolute URL, or a path relative to the index.
    pub url: String,
    pub sha256: String,
}

fn any_version() -> VersionReq {
    VersionReq::STAR
}

impl Index {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        let idx: Index =
            serde_json::from_slice(raw).map_err(|e| Error::invalid(format!("store index: {e}")))?;
        if idx.version != INDEX_VERSION {
            return Err(Error::invalid(format!(
                "store index version {} is not supported (expected {INDEX_VERSION})",
                idx.version
            )));
        }
        Ok(idx)
    }

    pub fn find(&self, id: &str) -> Option<&StoreModule> {
        self.modules.iter().find(|m| m.id == id)
    }
}

impl Release {
    /// Artifact for `target`, preferring an exact match over `any`.
    pub fn artifact_for(&self, target: &str) -> Option<&Artifact> {
        self.artifacts
            .iter()
            .find(|a| a.target == target)
            .or_else(|| self.artifacts.iter().find(|a| a.target == ANY_TARGET))
    }

    pub fn supports_engine(&self, engine: &Version) -> bool {
        engine_matches(&self.engine, engine)
    }
}

impl StoreModule {
    pub fn release(&self, version: &Version) -> Option<&Release> {
        self.releases.iter().find(|r| &r.version == version)
    }

    /// Highest release that supports `engine` and has an artifact for
    /// `target`. Prereleases only when `allow_prerelease`.
    pub fn best_release(
        &self,
        engine: &Version,
        target: &str,
        allow_prerelease: bool,
    ) -> Option<(&Release, &Artifact)> {
        self.releases
            .iter()
            .filter(|r| allow_prerelease || r.version.pre.is_empty())
            .filter(|r| r.supports_engine(engine))
            .filter_map(|r| r.artifact_for(target).map(|a| (r, a)))
            .max_by(|a, b| a.0.version.cmp(&b.0.version))
    }

    /// Case-insensitive match on id, name and description.
    pub fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        q.is_empty()
            || self.id.to_lowercase().contains(&q)
            || self.name.to_lowercase().contains(&q)
            || self.description.to_lowercase().contains(&q)
    }
}

/// Where an index or artifact lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    Http(String),
    File(PathBuf),
}

fn is_http(s: &str) -> bool {
    let l = s.trim().to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

fn file_url_path(s: &str) -> Result<PathBuf> {
    let url = reqwest::Url::parse(s).map_err(|e| Error::invalid(format!("`{s}`: {e}")))?;
    url.to_file_path()
        .map_err(|_| Error::invalid(format!("`{s}` is not a local file URL")))
}

/// Location of an index URL or path.
pub fn index_location(url: &str) -> Result<Location> {
    let u = url.trim();
    if u.is_empty() {
        return Err(Error::config("modules.registry_url is empty"));
    }
    if is_http(u) {
        Ok(Location::Http(u.to_string()))
    } else if u.to_ascii_lowercase().starts_with("file://") {
        Ok(Location::File(file_url_path(u)?))
    } else {
        Ok(Location::File(PathBuf::from(u)))
    }
}

/// Resolves an artifact URL against the index it came from. A remote
/// index may only point at remote artifacts.
pub fn resolve(index_url: &str, artifact_url: &str) -> Result<Location> {
    let a = artifact_url.trim();
    let base = index_location(index_url)?;
    if is_http(a) {
        return Ok(Location::Http(a.to_string()));
    }
    match base {
        Location::Http(b) => {
            if a.to_ascii_lowercase().starts_with("file:") || Path::new(a).is_absolute() {
                return Err(Error::invalid(format!(
                    "artifact `{a}` points at a local file but the store is remote"
                )));
            }
            let base =
                reqwest::Url::parse(&b).map_err(|e| Error::invalid(format!("`{b}`: {e}")))?;
            let joined = base
                .join(a)
                .map_err(|e| Error::invalid(format!("artifact `{a}`: {e}")))?;
            Ok(Location::Http(joined.to_string()))
        }
        Location::File(index_path) => {
            if a.to_ascii_lowercase().starts_with("file://") {
                return Ok(Location::File(file_url_path(a)?));
            }
            let p = Path::new(a);
            if p.is_absolute() {
                return Ok(Location::File(p.to_path_buf()));
            }
            let dir = index_path.parent().unwrap_or_else(|| Path::new("."));
            Ok(Location::File(dir.join(p)))
        }
    }
}

/// Store client with a short-lived cache of remote indexes.
pub struct Registry {
    client: reqwest::Client,
    ttl: Duration,
    cache: Mutex<HashMap<String, (Instant, Index)>>,
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

impl Registry {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent(format!("oshi-engine/{}", oshi_core::ENGINE_VERSION))
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            ttl: CACHE_TTL,
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    pub fn clear_cache(&self) {
        if let Ok(mut c) = self.cache.lock() {
            c.clear();
        }
    }

    /// Reads the index. Remote indexes are cached for [`CACHE_TTL`];
    /// local files are read every time.
    pub async fn fetch(&self, url: &str) -> Result<Index> {
        match index_location(url)? {
            Location::File(p) => {
                let raw = tokio::fs::read(&p)
                    .await
                    .map_err(|e| Error::from(e).context(format!("store index {}", p.display())))?;
                Index::parse(&raw)
            }
            Location::Http(u) => {
                if let Ok(c) = self.cache.lock()
                    && let Some((at, idx)) = c.get(&u)
                    && at.elapsed() < self.ttl
                {
                    return Ok(idx.clone());
                }
                let text =
                    oshi_update::archive::fetch_text(&self.client, &u, MAX_INDEX_BYTES).await?;
                let idx = Index::parse(text.as_bytes())?;
                if let Ok(mut c) = self.cache.lock() {
                    c.insert(u, (Instant::now(), idx.clone()));
                }
                Ok(idx)
            }
        }
    }

    /// Downloads or copies an artifact to `dest` and returns its sha256.
    pub async fn download(
        &self,
        index_url: &str,
        artifact_url: &str,
        dest: &Path,
    ) -> Result<String> {
        match resolve(index_url, artifact_url)? {
            Location::Http(u) => {
                oshi_update::archive::download(&self.client, &u, dest, MAX_ARTIFACT_BYTES).await
            }
            Location::File(p) => {
                let d = dest.to_path_buf();
                tokio::task::spawn_blocking(move || oshi_update::archive::copy_hashed(&p, &d))
                    .await
                    .map_err(|e| Error::internal(format!("copy task: {e}")))?
            }
        }
    }
}
