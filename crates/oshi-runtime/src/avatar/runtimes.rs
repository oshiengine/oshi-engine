//! Runtimes the browser needs to draw avatars. None of them is shipped:
//! the owner fetches each one from its official URL after accepting its
//! license, or uploads a copy. They are kept under `<data>/runtimes/` and
//! served same-origin.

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
