//! Signed file URLs.
//!
//! Browsers load scene backgrounds and Live2D files by plain URL (`<img>`,
//! CSS, the Live2D loader resolving paths inside `model3.json`), so they
//! cannot send an API key. Those URLs carry a token instead:
//! `<id>.<expires unix>.<mac>`, where the MAC is the first 16 bytes of
//! HMAC-SHA256 over `<kind>:<id>:<expires>`, hex. The key is made once and
//! kept in the settings table.
//!
//! Expiry is rounded to six-hour steps so a URL stays the same for a while
//! and browsers can cache the files. A token is valid for 12 to 18 hours.

use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use oshi_core::Result;
use sha2::Sha256;

use crate::Engine;

const KEY: &str = "files.signing_key";
const STEP_SECS: i64 = 6 * 3600;
const STEPS: i64 = 3;

/// What a token unlocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// Every file of one Live2D model.
    Live2d,
    /// One media file used as a scene background.
    Background,
}

impl FileKind {
    fn tag(self) -> &'static str {
        match self {
            FileKind::Live2d => "live2d",
            FileKind::Background => "background",
        }
    }
}

fn mac(key: &[u8], kind: FileKind, id: &str, exp: i64) -> Option<String> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).ok()?;
    m.update(format!("{}:{id}:{exp}", kind.tag()).as_bytes());
    let out = m.finalize().into_bytes();
    Some(hex::encode(&out[..16]))
}

/// Compares two strings in constant time for equal lengths.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

impl Engine {
    async fn signing_key(&self) -> Result<Vec<u8>> {
        if let Ok(k) = self.inner.signing_key.lock()
            && let Some(k) = k.as_ref()
        {
            return Ok(k.clone());
        }
        let now = self.now();
        let stored: Option<String> = self
            .inner
            .db
            .call(|c| oshi_store::settings::get(c, KEY))
            .await?;
        let key = match stored
            .and_then(|h| hex::decode(h).ok())
            .filter(|k| k.len() >= 32)
        {
            Some(k) => k,
            None => {
                let mut k = vec![0u8; 32];
                getrandom::fill(&mut k)
                    .map_err(|e| oshi_core::Error::internal(format!("random: {e}")))?;
                let h = hex::encode(&k);
                self.inner
                    .db
                    .call(move |c| oshi_store::settings::set(c, KEY, &h, now))
                    .await?;
                k
            }
        };
        if let Ok(mut slot) = self.inner.signing_key.lock() {
            *slot = Some(key.clone());
        }
        Ok(key)
    }

    /// A token for `id`, valid for at least 12 hours from `now`.
    pub async fn sign_file(&self, kind: FileKind, id: &str) -> Result<(String, DateTime<Utc>)> {
        let now = self.now().timestamp();
        let exp = (now.div_euclid(STEP_SECS) + STEPS) * STEP_SECS;
        let key = self.signing_key().await?;
        let sig =
            mac(&key, kind, id, exp).ok_or_else(|| oshi_core::Error::internal("signing key"))?;
        let at = DateTime::from_timestamp(exp, 0).unwrap_or_else(|| self.now());
        Ok((format!("{id}.{exp}.{sig}"), at))
    }

    /// The id a token unlocks, when it is valid now.
    pub async fn verify_file(&self, kind: FileKind, token: &str) -> Option<String> {
        let mut parts = token.rsplitn(3, '.');
        let (sig, exp, id) = (parts.next()?, parts.next()?, parts.next()?);
        let exp: i64 = exp.parse().ok()?;
        if exp <= self.now().timestamp() || id.is_empty() {
            return None;
        }
        let key = self.signing_key().await.ok()?;
        let want = mac(&key, kind, id, exp)?;
        same(&want, sig).then(|| id.to_string())
    }
}
