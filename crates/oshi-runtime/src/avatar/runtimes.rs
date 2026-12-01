//! Runtimes the browser needs to draw avatars. None of them is shipped:
//! the owner fetches each one from its official URL after accepting its
//! license, or uploads a copy. They are kept under `<data>/runtimes/` and
//! served same-origin.

use std::io::Read as _;

use chrono::{DateTime, Utc};
use oshi_core::hash::sha256_hex;
use oshi_core::paths::write_atomic;
use oshi_core::{Error, Result};
use serde::{Deserialize, Serialize};

use crate::Engine;

/// File name of Cubism Core in `<data>/runtimes/cubism-core/`.
pub const CORE_FILE: &str = "live2dcubismcore.min.js";
const CORE_DIR: &str = "cubism-core";
const INFO: &str = "info.json";
/// License that applies to Cubism Core.
pub const CORE_LICENSE_URL: &str =
    "https://www.live2d.com/eula/live2d-proprietary-software-license-agreement_en.html";
pub const CORE_MAX_BYTES: usize = 8 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreInfo {
    pub size: u64,
    pub sha256: String,
    pub installed_at: DateTime<Utc>,
    /// Where it was downloaded from; `None` when uploaded.
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CoreStatus {
    pub installed: bool,
    #[serde(flatten)]
    pub info: Option<CoreInfo>,
    /// Where the browser loads it from.
    pub url: &'static str,
    /// The URL a fetch downloads from.
    pub fetch_url: String,
    pub license_url: &'static str,
}

/// The Spine Runtimes License, which the owner accepts before a download.
pub const SPINE_LICENSE_URL: &str = "https://esotericsoftware.com/spine-runtimes-license";

/// One official `spine-webgl` build. Spine data loads only in a runtime of
/// the same major and minor version, so each version has its own.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct SpineBuild {
    /// `major.minor`, as in the skeleton.
    pub version: &'static str,
    /// The exact build: an npm version or a commit of the branch.
    pub build: &'static str,
    pub url: &'static str,
    /// For an npm tarball, the file inside it.
    #[serde(skip)]
    pub inner: Option<&'static str>,
    /// Of the script itself. A download that differs is refused.
    pub sha256: &'static str,
    /// Whether it reads binary `.skel` files (3.6 and 3.7 read JSON only).
    pub binary: bool,
}

/// Every Spine version avatars can use. Add a row when games move to a
/// newer one; nothing else needs to change.
pub const SPINE_BUILDS: &[SpineBuild] = &[
    SpineBuild {
        version: "3.6",
        build: "3.6@654c20e",
        url: "https://raw.githubusercontent.com/EsotericSoftware/spine-runtimes/654c20e5b0e523040b6366bbd1042510d2645134/spine-ts/build/spine-webgl.js",
        inner: None,
        sha256: "2883daee81ae60b25f6205b83feb82b76812bf63cfdf0886f04f390b12891794",
        binary: false,
    },
    SpineBuild {
        version: "3.7",
        build: "3.7@9639bcc",
        url: "https://raw.githubusercontent.com/EsotericSoftware/spine-runtimes/9639bcc81722d7178fd9d1cdc1a3d55a4c91f989/spine-ts/build/spine-webgl.js",
        inner: None,
        sha256: "4af855a371895649bd153d28ae428012ccfac3eaf7a8416b183a68b650604891",
        binary: false,
    },
    SpineBuild {
        version: "3.8",
        build: "3.8@8b4844b",
        url: "https://raw.githubusercontent.com/EsotericSoftware/spine-runtimes/8b4844bd4b193ba9e54487ed397a777993cbad56/spine-ts/build/spine-webgl.js",
        inner: None,
        sha256: "4b108bad314c152bf0ff7a7f56fce5c98073f05a2bfa53e880d6c24b6f7c3aa5",
        binary: true,
    },
    SpineBuild {
        version: "4.0",
        build: "4.0.31",
        url: "https://registry.npmjs.org/@esotericsoftware/spine-webgl/-/spine-webgl-4.0.31.tgz",
        inner: Some("package/dist/iife/spine-webgl.js"),
        sha256: "d82e2c32d2fbe2d47d461da5b8dd3b9daac1fbfeda74e6476114d5d70619185a",
        binary: true,
    },
    SpineBuild {
        version: "4.1",
        build: "4.1.56",
        url: "https://registry.npmjs.org/@esotericsoftware/spine-webgl/-/spine-webgl-4.1.56.tgz",
        inner: Some("package/dist/iife/spine-webgl.js"),
        sha256: "bee9d7dbc36cb5c37f1f999e4b68e7f735ffd09c4b4ca667ae50fc7d4429aeff",
        binary: true,
    },
    SpineBuild {
        version: "4.2",
        build: "4.2.120",
        url: "https://registry.npmjs.org/@esotericsoftware/spine-webgl/-/spine-webgl-4.2.120.tgz",
        inner: Some("package/dist/iife/spine-webgl.js"),
        sha256: "98e11bb97abf3dd8df842b6409978d0cfdc6d4ab6d7095ba90ca7810bcf0ebec",
        binary: true,
    },
];

/// The build for a `major.minor` version.
pub fn spine_runtime(version: &str) -> Option<&'static SpineBuild> {
    SPINE_BUILDS.iter().find(|b| b.version == version)
}

/// Supported Spine versions, oldest first.
pub fn spine_versions() -> Vec<&'static str> {
    SPINE_BUILDS.iter().map(|b| b.version).collect()
}

fn looks_like_core(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(64 << 10)];
    std::str::from_utf8(bytes).is_ok()
        && head
            .windows(b"Live2DCubismCore".len())
            .any(|w| w == b"Live2DCubismCore")
}

/// Downloads `url` with a size cap that also holds while it streams.
pub(crate) async fn download(url: &str, max: usize) -> Result<Vec<u8>> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .user_agent(concat!("OshiEngine/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(Error::backend)?;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| Error::unavailable(format!("{url}: {e}")))?;
    if !resp.status().is_success() {
        return Err(Error::unavailable(format!("{url}: HTTP {}", resp.status())));
    }
    if resp.content_length().is_some_and(|n| n as usize > max) {
        return Err(Error::invalid(format!("{url} is too large")));
    }
    let mut resp = resp;
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| Error::unavailable(format!("{url}: {e}")))?
    {
        if bytes.len() + chunk.len() > max {
            return Err(Error::invalid(format!("{url} is too large")));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn remove_files(dir: &std::path::Path, names: &[&str]) -> Result<bool> {
    let mut existed = false;
    for f in names {
        match std::fs::remove_file(dir.join(f)) {
            Ok(()) => existed = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(existed)
}

impl Engine {
    fn core_dir(&self) -> std::path::PathBuf {
        self.inner.paths.runtimes_dir().join(CORE_DIR)
    }

    pub fn cubism_core_status(&self) -> CoreStatus {
        let dir = self.core_dir();
        let info: Option<CoreInfo> = std::fs::read_to_string(dir.join(INFO))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .filter(|_| dir.join(CORE_FILE).is_file());
        CoreStatus {
            installed: info.is_some(),
            info,
            url: "/v1/avatars/runtimes/cubism-core.js",
            fetch_url: self.config().avatar.core_url,
            license_url: CORE_LICENSE_URL,
        }
    }

    /// Stores Cubism Core after checking it looks like the real file.
    pub async fn cubism_core_install(
        &self,
        bytes: Vec<u8>,
        source_url: Option<String>,
    ) -> Result<CoreStatus> {
        if bytes.is_empty() || bytes.len() > CORE_MAX_BYTES {
            return Err(Error::invalid(format!(
                "Cubism Core must be between 1 byte and {} MB",
                CORE_MAX_BYTES >> 20
            )));
        }
        if !looks_like_core(&bytes) {
            return Err(Error::invalid(
                "this does not look like live2dcubismcore.min.js",
            ));
        }
        let info = CoreInfo {
            size: bytes.len() as u64,
            sha256: sha256_hex(&bytes),
            installed_at: self.now(),
            source_url,
        };
        let dir = self.core_dir();
        write_atomic(&dir.join(CORE_FILE), &bytes)?;
        write_atomic(
            &dir.join(INFO),
            serde_json::to_string_pretty(&info)?.as_bytes(),
        )?;
        tracing::info!(size = info.size, "cubism core installed");
        self.avatar_changed();
        Ok(self.cubism_core_status())
    }

    /// Downloads Cubism Core from `avatar.core_url`.
    pub async fn cubism_core_fetch(&self) -> Result<CoreStatus> {
        let url = self.config().avatar.core_url.trim().to_string();
        if url.is_empty() {
            return Err(Error::config("avatar.core_url is empty"));
        }
        let bytes = download(&url, CORE_MAX_BYTES).await?;
        self.cubism_core_install(bytes, Some(url)).await
    }

    pub async fn cubism_core_bytes(&self) -> Result<Vec<u8>> {
        tokio::fs::read(self.core_dir().join(CORE_FILE))
            .await
            .map_err(|_| Error::not_found("Cubism Core is not installed"))
    }

    pub async fn cubism_core_remove(&self) -> Result<bool> {
        let existed = remove_files(&self.core_dir(), &[CORE_FILE, INFO])?;
        if existed {
            self.avatar_changed();
        }
        Ok(existed)
    }
}

// ---- Spine ----------------------------------------------------------------------

/// Settings table key for the owner's acceptance of the Spine license.
const SPINE_LICENSE_KEY: &str = "avatars.spine_license";
/// Largest script and npm tarball accepted.
const SPINE_MAX_BYTES: usize = 4 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LicenseAcceptance {
    pub accepted_at: DateTime<Utc>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpineInstalled {
    pub size: u64,
    pub sha256: String,
    pub installed_at: DateTime<Utc>,
    /// Where it came from; `None` when the owner uploaded it.
    pub source_url: Option<String>,
    /// Whether it is the pinned official build.
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpineBuildStatus {
    #[serde(flatten)]
    pub build: SpineBuild,
    pub installed: Option<SpineInstalled>,
    /// An imported avatar uses this version.
    pub needed: bool,
    /// Where the browser loads it from.
    pub script_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpineStatus {
    pub license_url: &'static str,
    pub accepted: Option<LicenseAcceptance>,
    pub builds: Vec<SpineBuildStatus>,
}

/// URL the browser loads a Spine build from.
pub fn spine_script_url(version: &str) -> String {
    format!("/v1/avatars/runtimes/spine-{version}.js")
}

/// A spine-webgl build defines the `spine` global with these in it.
fn looks_like_spine(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    text.contains("var spine")
        && ["SkeletonJson", "AssetManager", "AnimationState"]
            .iter()
            .all(|n| text.contains(n))
}

/// The file `inner` from a gzipped npm tarball.
fn from_tarball(tgz: &[u8], inner: &str) -> Result<Vec<u8>> {
    let gz = flate2::read::GzDecoder::new(tgz);
    let mut ar = tar::Archive::new(gz);
    for entry in ar
        .entries()
        .map_err(|e| Error::invalid(format!("tarball: {e}")))?
    {
        let mut e = entry.map_err(|e| Error::invalid(format!("tarball: {e}")))?;
        let path = e
            .path()
            .map_err(|e| Error::invalid(format!("tarball: {e}")))?
            .to_string_lossy()
            .into_owned();
        if path == inner {
            if e.size() as usize > SPINE_MAX_BYTES {
                return Err(Error::invalid(format!("{inner} is too large")));
            }
            let mut out = Vec::new();
            std::io::Read::read_to_end(&mut (&mut e).take(SPINE_MAX_BYTES as u64 + 1), &mut out)
                .map_err(|e| Error::invalid(format!("tarball: {e}")))?;
            return Ok(out);
        }
    }
    Err(Error::invalid(format!("the tarball has no {inner}")))
}

impl Engine {
    fn spine_dir(&self, version: &str) -> std::path::PathBuf {
        self.inner
            .paths
            .runtimes_dir()
            .join(format!("spine-{version}"))
    }

    fn spine_installed(&self, version: &str) -> Option<SpineInstalled> {
        let dir = self.spine_dir(version);
        std::fs::read_to_string(dir.join(INFO))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .filter(|_| dir.join("spine-webgl.js").is_file())
    }

    /// Spine versions the imported avatars use.
    pub fn spine_needed(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .avatars()
            .iter()
            .flat_map(|a| a.skeletons.iter().map(|s| s.runtime.clone()))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    pub async fn spine_license(&self) -> Option<LicenseAcceptance> {
        self.inner
            .db
            .call(|c| oshi_store::settings::get(c, SPINE_LICENSE_KEY))
            .await
            .ok()
            .flatten()
    }

    /// Records that the owner accepted the Spine Runtimes License.
    pub async fn spine_accept_license(&self) -> Result<()> {
        let now = self.now();
        let v = LicenseAcceptance {
            accepted_at: now,
            url: SPINE_LICENSE_URL.into(),
        };
        self.inner
            .db
            .call(move |c| oshi_store::settings::set(c, SPINE_LICENSE_KEY, &v, now))
            .await
    }

    pub async fn spine_status(&self) -> SpineStatus {
        let needed = self.spine_needed();
        SpineStatus {
            license_url: SPINE_LICENSE_URL,
            accepted: self.spine_license().await,
            builds: SPINE_BUILDS
                .iter()
                .map(|b| SpineBuildStatus {
                    build: *b,
                    installed: self.spine_installed(b.version),
                    needed: needed.iter().any(|v| v == b.version),
                    script_url: spine_script_url(b.version),
                })
                .collect(),
        }
    }

    /// Whether the Spine build for `version` is there.
    pub fn spine_ready(&self, version: &str) -> bool {
        self.spine_installed(version).is_some()
    }

    /// Stores a Spine build. Downloads must be the pinned file; an owner
    /// upload only has to look like spine-webgl, and says whether it is.
    pub async fn spine_install(
        &self,
        version: &str,
        bytes: Vec<u8>,
        source_url: Option<String>,
    ) -> Result<SpineStatus> {
        let build = spine_runtime(version).ok_or_else(|| {
            Error::invalid(format!(
                "Spine {version} is not supported; supported are {}",
                spine_versions().join(", ")
            ))
        })?;
        if bytes.is_empty() || bytes.len() > SPINE_MAX_BYTES {
            return Err(Error::invalid(
                "a Spine runtime must be between 1 byte and 4 MB",
            ));
        }
        let sha256 = sha256_hex(&bytes);
        let pinned = sha256 == build.sha256;
        if source_url.is_some() && !pinned {
            return Err(Error::invalid(format!(
                "the Spine {version} runtime downloaded from {} has sha256 {sha256}, not the pinned {}; refused",
                build.url, build.sha256
            )));
        }
        if !pinned && !looks_like_spine(&bytes) {
            return Err(Error::invalid(
                "this does not look like a spine-webgl build",
            ));
        }
        let info = SpineInstalled {
            size: bytes.len() as u64,
            sha256,
            installed_at: self.now(),
            source_url,
            pinned,
        };
        let dir = self.spine_dir(version);
        write_atomic(&dir.join("spine-webgl.js"), &bytes)?;
        write_atomic(
            &dir.join(INFO),
            serde_json::to_string_pretty(&info)?.as_bytes(),
        )?;
        tracing::info!(version, pinned, "spine runtime installed");
        self.avatar_changed();
        Ok(self.spine_status().await)
    }

    /// Downloads the pinned build of `version` from its official URL.
    pub async fn spine_fetch_one(&self, version: &str) -> Result<()> {
        let build = spine_runtime(version)
            .ok_or_else(|| Error::invalid(format!("Spine {version} is not supported")))?;
        let raw = download(build.url, SPINE_MAX_BYTES).await?;
        let bytes = match build.inner {
            Some(inner) => {
                let inner = inner.to_string();
                tokio::task::spawn_blocking(move || from_tarball(&raw, &inner))
                    .await
                    .map_err(|e| Error::internal(format!("untar: {e}")))??
            }
            None => raw,
        };
        self.spine_install(version, bytes, Some(build.url.to_string()))
            .await?;
        Ok(())
    }

    /// Downloads `versions`, or every version an avatar needs that is
    /// missing. The license must have been accepted.
    pub async fn spine_fetch(&self, versions: Option<Vec<String>>) -> Result<SpineStatus> {
        if self.spine_license().await.is_none() {
            return Err(Error::invalid(format!(
                "the Spine runtimes are licensed software; accept the Spine Runtimes License ({SPINE_LICENSE_URL}) with accept_license: true"
            )));
        }
        let list = match versions {
            Some(v) => v,
            None => self
                .spine_needed()
                .into_iter()
                .filter(|v| !self.spine_ready(v))
                .collect(),
        };
        for v in &list {
            self.spine_fetch_one(v).await?;
        }
        Ok(self.spine_status().await)
    }

    /// After an import: fetch what the new avatar needs once the license
    /// was accepted. Failures are logged; the owner can fetch again.
    pub(crate) fn spine_fetch_missing(&self) {
        let engine = self.clone();
        tokio::spawn(async move {
            if engine.spine_license().await.is_none() {
                return;
            }
            if let Err(e) = engine.spine_fetch(None).await {
                tracing::warn!(error = %e, "could not fetch a spine runtime");
            }
        });
    }

    pub async fn spine_script(&self, version: &str) -> Result<Vec<u8>> {
        if spine_runtime(version).is_none() {
            return Err(Error::not_found("no such runtime"));
        }
        tokio::fs::read(self.spine_dir(version).join("spine-webgl.js"))
            .await
            .map_err(|_| Error::not_found(format!("the Spine {version} runtime is not installed")))
    }

    pub async fn spine_remove(&self, version: &str) -> Result<bool> {
        if spine_runtime(version).is_none() {
            return Ok(false);
        }
        let existed = remove_files(&self.spine_dir(version), &["spine-webgl.js", INFO])?;
        if existed {
            self.avatar_changed();
        }
        Ok(existed)
    }
}

/// A script the page loads before it draws an avatar.
#[derive(Debug, Clone, Serialize)]
pub struct RuntimeScript {
    /// `cubism-core`, `spine-4.2`, `cubism2`.
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub url: String,
    pub installed: bool,
}

/// What an avatar needs to be drawn.
#[derive(Debug, Clone, Serialize)]
pub struct RuntimeNeed {
    /// Every script is there.
    pub installed: bool,
    pub license_url: &'static str,
    pub scripts: Vec<RuntimeScript>,
}

impl Engine {
    /// The runtimes the page needs for `a`, in load order.
    pub fn avatar_runtime(&self, a: &super::Avatar) -> RuntimeNeed {
        let (license_url, scripts) = match a.kind {
            super::AvatarKind::Live2d => {
                let core = self.cubism_core_status();
                (
                    CORE_LICENSE_URL,
                    vec![RuntimeScript {
                        id: "cubism-core".into(),
                        version: None,
                        url: core.url.into(),
                        installed: core.installed,
                    }],
                )
            }
            super::AvatarKind::Cubism2 => {
                let st = self.cubism2_status();
                (
                    CUBISM2_LICENSE_URL,
                    vec![RuntimeScript {
                        id: "cubism2".into(),
                        version: None,
                        url: st.url.into(),
                        installed: st.installed,
                    }],
                )
            }
            super::AvatarKind::Spine => {
                let mut versions: Vec<&str> = a.shown().map(|s| s.runtime.as_str()).collect();
                versions.sort();
                versions.dedup();
                (
                    SPINE_LICENSE_URL,
                    versions
                        .into_iter()
                        .map(|v| RuntimeScript {
                            id: format!("spine-{v}"),
                            version: Some(v.to_string()),
                            url: spine_script_url(v),
                            installed: self.spine_ready(v),
                        })
                        .collect(),
                )
            }
        };
        RuntimeNeed {
            installed: scripts.iter().all(|s| s.installed),
            license_url,
            scripts,
        }
    }
}

// ---- Cubism 2 -------------------------------------------------------------------

/// Live2D's SDK licenses; the Cubism 2 runtime is no longer offered for
/// download, so the owner uploads a copy they have.
pub const CUBISM2_LICENSE_URL: &str = "https://www.live2d.com/en/sdk/license/";
const CUBISM2_DIR: &str = "cubism2";
const CUBISM2_FILE: &str = "live2d.min.js";
pub const CUBISM2_MAX_BYTES: usize = 4 << 20;

/// `live2d.min.js` defines the `Live2D` global and `Live2DModelWebGL`.
fn looks_like_cubism2(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    text.contains("Live2DModelWebGL") && text.contains("Live2D")
}

#[derive(Debug, Clone, Serialize)]
pub struct Cubism2Status {
    pub installed: bool,
    #[serde(flatten)]
    pub info: Option<CoreInfo>,
    pub url: &'static str,
    pub license_url: &'static str,
}

impl Engine {
    fn cubism2_dir(&self) -> std::path::PathBuf {
        self.inner.paths.runtimes_dir().join(CUBISM2_DIR)
    }

    pub fn cubism2_status(&self) -> Cubism2Status {
        let dir = self.cubism2_dir();
        let info: Option<CoreInfo> = std::fs::read_to_string(dir.join(INFO))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .filter(|_| dir.join(CUBISM2_FILE).is_file());
        Cubism2Status {
            installed: info.is_some(),
            info,
            url: "/v1/avatars/runtimes/cubism2.js",
            license_url: CUBISM2_LICENSE_URL,
        }
    }

    /// Stores the Cubism 2 runtime the owner uploaded.
    pub async fn cubism2_install(&self, bytes: Vec<u8>) -> Result<Cubism2Status> {
        if bytes.is_empty() || bytes.len() > CUBISM2_MAX_BYTES {
            return Err(Error::invalid(
                "the Cubism 2 runtime must be between 1 byte and 4 MB",
            ));
        }
        if !looks_like_cubism2(&bytes) {
            return Err(Error::invalid("this does not look like live2d.min.js"));
        }
        let info = CoreInfo {
            size: bytes.len() as u64,
            sha256: sha256_hex(&bytes),
            installed_at: self.now(),
            source_url: None,
        };
        let dir = self.cubism2_dir();
        write_atomic(&dir.join(CUBISM2_FILE), &bytes)?;
        write_atomic(
            &dir.join(INFO),
            serde_json::to_string_pretty(&info)?.as_bytes(),
        )?;
        tracing::info!(size = info.size, "cubism 2 runtime installed");
        self.avatar_changed();
        Ok(self.cubism2_status())
    }

    pub async fn cubism2_bytes(&self) -> Result<Vec<u8>> {
        tokio::fs::read(self.cubism2_dir().join(CUBISM2_FILE))
            .await
            .map_err(|_| Error::not_found("the Cubism 2 runtime is not installed"))
    }

    pub async fn cubism2_remove(&self) -> Result<bool> {
        let existed = remove_files(&self.cubism2_dir(), &[CUBISM2_FILE, INFO])?;
        if existed {
            self.avatar_changed();
        }
        Ok(existed)
    }
}
