//! Direct page downloads: SSRF checks on every hop, a size cap, and a
//! guess at what kind of document came back.

use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, CONTENT_TYPE, LOCATION};
use url::Url;

use crate::ssrf::{self, GuardedResolver, Policy, Refusal};

/// Redirects followed at most.
pub const MAX_REDIRECTS: usize = 5;

/// Honest, browser-like User-Agent naming the module.
pub fn user_agent() -> String {
    format!(
        "Mozilla/5.0 (compatible; OshiBrowser/{}; +https://github.com/oshiengine/oshi-engine)",
        env!("CARGO_PKG_VERSION")
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Html,
    Text,
    Json,
    /// XML feeds and documents; read like HTML.
    Xml,
    Pdf,
    /// Images, audio, video, archives and other files.
    Binary,
}

#[derive(Debug)]
pub struct Fetched {
    /// Where the last redirect ended.
    pub url: Url,
    pub kind: Kind,
    /// The media type as sent, or as guessed.
    pub mime: String,
    pub text: String,
    /// The download stopped at the size cap.
    pub truncated: bool,
}

#[derive(Debug)]
pub enum FetchError {
    Refused(Refusal),
    Status(u16),
    TooManyRedirects,
    Timeout,
    Network(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::Refused(r) => write!(f, "refused: {r}"),
            FetchError::Status(s) => write!(f, "status {s}"),
            FetchError::TooManyRedirects => write!(f, "too many redirects"),
            FetchError::Timeout => write!(f, "timed out"),
            FetchError::Network(e) => write!(f, "network: {e}"),
        }
    }
}

/// A refusal from the guarded resolver sits somewhere in the error chain.
fn refusal_in(e: &reqwest::Error) -> Option<Refusal> {
    let mut src: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(s) = src {
        if let Some(r) = s.downcast_ref::<Refusal>() {
            return Some(r.clone());
        }
        src = s.source();
    }
    None
}

fn network(e: reqwest::Error) -> FetchError {
    if let Some(r) = refusal_in(&e) {
        return FetchError::Refused(r);
    }
    if e.is_timeout() {
        return FetchError::Timeout;
    }
    // The chain says more than the top error ("error sending request").
    let mut msg = e.to_string();
    let mut src = std::error::Error::source(&e);
    while let Some(s) = src {
        msg = format!("{msg}: {s}");
        src = s.source();
    }
    FetchError::Network(msg)
}

pub struct Fetcher {
    client: reqwest::Client,
    policy: Arc<Policy>,
    max_bytes: usize,
    language: String,
}

impl Fetcher {
    pub fn new(
        policy: Arc<Policy>,
        timeout: Duration,
        max_bytes: usize,
        language: &str,
    ) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(user_agent())
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(GuardedResolver::new(policy.clone())))
            // Direct only, so the address checks see the real server.
            .no_proxy()
            .connect_timeout(timeout.min(Duration::from_secs(5)))
            .timeout(timeout)
            .build()?;
        Ok(Self {
            client,
            policy,
            max_bytes,
            language: language.trim().to_string(),
        })
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Downloads `url`, following redirects by hand so each hop is checked.
    /// Stops at `deadline`.
    pub async fn get(&self, url: Url, deadline: Instant) -> Result<Fetched, FetchError> {
        let mut url = url;
        for _ in 0..=MAX_REDIRECTS {
            ssrf::check_resolved(&url, &self.policy)
                .await
                .map_err(FetchError::Refused)?;
            let left = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or(FetchError::Timeout)?;
            let mut req = self.client.get(url.clone()).timeout(left).header(
                ACCEPT,
                "text/html,application/xhtml+xml,text/plain;q=0.9,application/json;q=0.8,*/*;q=0.5",
            );
            if !self.language.is_empty() {
                req = req.header(ACCEPT_LANGUAGE, format!("{},*;q=0.5", self.language));
            }
            let resp = req.send().await.map_err(network)?;
            let status = resp.status();
            if status.is_redirection() {
                let next = resp
                    .headers()
                    .get(LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|l| url.join(l).ok())
                    .ok_or(FetchError::Status(status.as_u16()))?;
                url = next;
                continue;
            }
            if !status.is_success() {
                return Err(FetchError::Status(status.as_u16()));
            }
            let header_type = resp
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let (body, truncated) = self.read_capped(resp).await?;
            let (mime, charset) = split_content_type(&header_type);
            let kind = classify(&mime, &body);
            let text = match kind {
                Kind::Pdf | Kind::Binary => String::new(),
                _ => decode(&body, charset.as_deref(), kind),
            };
            let mime = if mime.is_empty() {
                guessed_mime(kind).to_string()
            } else {
                mime
            };
            return Ok(Fetched {
                url,
                kind,
                mime,
                text,
                truncated,
            });
        }
        Err(FetchError::TooManyRedirects)
    }

    async fn read_capped(
        &self,
        mut resp: reqwest::Response,
    ) -> Result<(Vec<u8>, bool), FetchError> {
        let mut body: Vec<u8> = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(network)? {
            let room = self.max_bytes.saturating_sub(body.len());
            if chunk.len() >= room {
                body.extend_from_slice(&chunk[..room]);
                return Ok((body, true));
            }
            body.extend_from_slice(&chunk);
        }
        Ok((body, false))
    }
}

/// `text/html; charset=utf-8` → (`text/html`, `utf-8`).
pub fn split_content_type(v: &str) -> (String, Option<String>) {
    let mut parts = v.split(';');
    let mime = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let charset = parts.find_map(|p| {
        let (k, v) = p.split_once('=')?;
        (k.trim().eq_ignore_ascii_case("charset"))
            .then(|| v.trim().trim_matches('"').to_ascii_lowercase())
    });
    (mime, charset)
}

/// What the body is, from the declared type and its first bytes.
pub fn classify(mime: &str, body: &[u8]) -> Kind {
    let head = &body[..body.len().min(1024)];
    if head.starts_with(b"%PDF-") || mime == "application/pdf" {
        return Kind::Pdf;
    }
    match mime {
        // Before the +xml rule: SVG is an image.
        m if m.starts_with("image/")
            || m.starts_with("audio/")
            || m.starts_with("video/")
            || m.starts_with("font/") =>
        {
            return Kind::Binary;
        }
        "text/html" | "application/xhtml+xml" => return Kind::Html,
        "application/json" | "text/json" => return Kind::Json,
        m if m.ends_with("+json") => return Kind::Json,
        "application/xml" | "text/xml" => return Kind::Xml,
        m if m.ends_with("+xml") => return Kind::Xml,
        m if m.starts_with("text/") => return Kind::Text,
        _ => {}
    }
    // Unknown or generic types: look at the bytes.
    if head.contains(&0) {
        return Kind::Binary;
    }
    let start: Vec<u8> = head
        .iter()
        .skip_while(|b| b.is_ascii_whitespace() || **b == 0xEF || **b == 0xBB || **b == 0xBF)
        .take(256)
        .map(u8::to_ascii_lowercase)
        .collect();
    let has = |needle: &[u8]| start.windows(needle.len()).any(|w| w == needle);
    if start.starts_with(b"<!doctype html") || has(b"<html") || has(b"<head") || has(b"<body") {
        Kind::Html
    } else if start.starts_with(b"<?xml") {
        Kind::Xml
    } else if start.starts_with(b"{") || start.starts_with(b"[") {
        Kind::Json
    } else if std::str::from_utf8(head).is_ok() || mime.is_empty() {
        Kind::Text
    } else {
        Kind::Binary
    }
}

fn guessed_mime(kind: Kind) -> &'static str {
    match kind {
        Kind::Html => "text/html",
        Kind::Text => "text/plain",
        Kind::Json => "application/json",
        Kind::Xml => "application/xml",
        Kind::Pdf => "application/pdf",
        Kind::Binary => "application/octet-stream",
    }
}

/// Text from bytes: the declared charset, a `<meta charset>` for HTML, a
/// byte order mark, else UTF-8 with replacement characters.
pub fn decode(body: &[u8], charset: Option<&str>, kind: Kind) -> String {
    let declared = charset.map(str::to_string).or_else(|| {
        (kind == Kind::Html || kind == Kind::Xml)
            .then(|| meta_charset(body))
            .flatten()
    });
    let enc = declared
        .and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let (text, _, _) = enc.decode(body);
    text.into_owned()
}

/// `<meta charset="...">` or `<meta http-equiv content="...; charset=...">`
/// in the first 2 KB.
fn meta_charset(body: &[u8]) -> Option<String> {
    let head = String::from_utf8_lossy(&body[..body.len().min(2048)]).to_ascii_lowercase();
    let i = head.find("charset=")?;
    let rest = &head[i + "charset=".len()..];
    let label: String = rest
        .trim_start_matches(['"', '\''])
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    (!label.is_empty()).then_some(label)
}

/// What a file kind is called in a sentence.
pub fn kind_name(mime: &str) -> &'static str {
    let top = mime.split('/').next().unwrap_or("");
    match top {
        "image" => "an image",
        "audio" => "an audio file",
        "video" => "a video",
        "font" => "a font file",
        _ if mime.contains("zip") || mime.contains("compressed") || mime.contains("tar") => {
            "an archive"
        }
        _ if mime.contains("msword")
            || mime.contains("officedocument")
            || mime.contains("opendocument") =>
        {
            "an office document"
        }
        _ => "a file",
    }
}
