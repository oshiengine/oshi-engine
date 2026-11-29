//! Bearer-token authentication. WebSocket clients in browsers cannot set
//! headers, so `?token=` is accepted as well.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use oshi_auth::Principal;
use oshi_core::Error;
use oshi_core::scope::Scope;

use crate::ApiState;
use crate::error::ApiError;

/// Verified tokens are cached briefly so every request does not hit SQLite.
#[derive(Default)]
pub struct AuthCache {
    entries: Mutex<HashMap<String, (Principal, Instant)>>,
}

const CACHE_TTL: Duration = Duration::from_secs(30);

impl AuthCache {
    fn get(&self, token: &str) -> Option<Principal> {
        let map = self.entries.lock().ok()?;
        map.get(token)
            .filter(|(_, at)| at.elapsed() < CACHE_TTL)
            .map(|(p, _)| p.clone())
    }

    fn put(&self, token: &str, p: &Principal) {
        if let Ok(mut map) = self.entries.lock() {
            if map.len() > 512 {
                map.retain(|_, (_, at)| at.elapsed() < CACHE_TTL);
            }
            map.insert(token.to_string(), (p.clone(), Instant::now()));
        }
    }

    /// Drops cached entries, e.g. after a key was revoked.
    pub fn clear(&self) {
        if let Ok(mut map) = self.entries.lock() {
            map.clear();
        }
    }
}

/// The authenticated caller.
pub struct Auth(pub Principal);

impl Auth {
    pub fn require(&self, scope: Scope) -> Result<(), ApiError> {
        self.0.require(scope).map_err(ApiError)
    }
}

fn token_from(parts: &Parts) -> Option<String> {
    if let Some(h) = parts.headers.get(axum::http::header::AUTHORIZATION)
        && let Ok(s) = h.to_str()
        && let Some(t) = s.strip_prefix("Bearer ")
    {
        return Some(t.trim().to_string());
    }
    parts.uri.query().and_then(|q| {
        q.split('&')
            .filter_map(|kv| kv.split_once('='))
            .find(|(k, _)| *k == "token")
            .map(|(_, v)| v.to_string())
    })
}

impl FromRequestParts<ApiState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ApiState,
    ) -> Result<Self, Self::Rejection> {
        let token =
            token_from(parts).ok_or_else(|| ApiError(Error::unauthorized("missing API key")))?;
        if let Some(p) = state.auth_cache.get(&token) {
            return Ok(Auth(p));
        }
        let now = state.engine.now();
        let t = token.clone();
        let p = state
            .engine
            .db()
            .call(move |c| oshi_auth::verify(c, &t, now))
            .await?;
        state.auth_cache.put(&token, &p);
        Ok(Auth(p))
    }
}
