//! Bearer-token authentication. WebSocket clients in browsers cannot set
//! headers, so `?token=` is accepted on the event stream only.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use oshi_auth::Principal;
use oshi_core::Error;
use oshi_core::scope::{AccessLevel, Scope};

use crate::ApiState;
use crate::error::ApiError;

/// Verified tokens are cached briefly so every request does not hit SQLite.
#[derive(Default)]
pub struct AuthCache {
    /// Principal, whether its user is turned off, when cached.
    entries: Mutex<HashMap<String, (Principal, bool, Instant)>>,
}

const CACHE_TTL: Duration = Duration::from_secs(30);

impl AuthCache {
    fn get(&self, token: &str) -> Option<(Principal, bool)> {
        let map = self.entries.lock().ok()?;
        map.get(token)
            .filter(|(_, _, at)| at.elapsed() < CACHE_TTL)
            .map(|(p, off, _)| (p.clone(), *off))
    }

    fn put(&self, token: &str, p: &Principal, off: bool) {
        if let Ok(mut map) = self.entries.lock() {
            if map.len() > 512 {
                map.retain(|_, (_, _, at)| at.elapsed() < CACHE_TTL);
            }
            map.insert(token.to_string(), (p.clone(), off, Instant::now()));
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

    /// Refuses keys of people chatting (user level): the route shows
    /// things about everyone.
    pub fn require_not_user(&self) -> Result<(), ApiError> {
        if self.0.level == AccessLevel::User {
            return Err(ApiError(Error::forbidden(
                "this route is for the owner, admins and modules",
            )));
        }
        Ok(())
    }
}

fn token_from(parts: &Parts) -> Option<String> {
    if let Some(h) = parts.headers.get(axum::http::header::AUTHORIZATION)
        && let Ok(s) = h.to_str()
        && let Some(t) = s.strip_prefix("Bearer ")
    {
        return Some(t.trim().to_string());
    }
    // Anywhere else a key in the URL could be shared or opened in a tab.
    if parts.uri.path() != "/v1/events" {
        return None;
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
        let now = state.engine.now();
        let (p, off) = match state.auth_cache.get(&token) {
            Some((p, off)) if p.expires_at.is_none_or(|e| e > now) => (p, off),
            _ => {
                let t = token.clone();
                let (p, off) = state
                    .engine
                    .db()
                    .call(move |c| {
                        let p = oshi_auth::verify(c, &t, now)?;
                        // Keys of people follow their user: gone or
                        // turned off (also: waiting for approval).
                        let off = match (p.level, p.user_id) {
                            (AccessLevel::User, Some(id)) => {
                                match oshi_store::users::get(c, &id)? {
                                    Some(u) => !u.enabled,
                                    None => {
                                        return Err(Error::unauthorized("this key's user is gone"));
                                    }
                                }
                            }
                            _ => false,
                        };
                        Ok((p, off))
                    })
                    .await?;
                state.auth_cache.put(&token, &p, off);
                (p, off)
            }
        };
        if off && !open_to_turned_off(parts) {
            return Err(ApiError(Error::forbidden(
                "this account is turned off or waiting for approval",
            )));
        }
        Ok(Auth(p))
    }
}

/// What a person whose account is off or waiting may still do: see who
/// they are, sign out, and the chat page with its pending notice.
fn open_to_turned_off(parts: &Parts) -> bool {
    let path = parts.uri.path();
    let get = parts.method == axum::http::Method::GET;
    matches!(
        path,
        "/v1/auth/me" | "/v1/auth/logout" | "/v1/events" | "/v1/messages"
    ) || (get
        && (matches!(
            path,
            "/v1/chats" | "/v1/time" | "/v1/character/profile" | "/v1/character/presence"
        ) || (path.starts_with("/v1/chats/") && path.ends_with("/messages"))))
}

/// Address of the client, for rate limits. Behind a reverse proxy on a
/// loopback or private address, the last `X-Forwarded-For` entry (the one
/// the proxy added) is used; otherwise the TCP peer.
pub struct ClientIp(pub String);

fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        let forwarded = parts
            .headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|v| v.trim().parse::<IpAddr>().ok());
        let ip = match (peer, forwarded) {
            (Some(p), Some(f)) if private(p) => Some(f),
            (None, Some(f)) => Some(f),
            (p, _) => p,
        };
        Ok(ClientIp(
            ip.map(|i| i.to_string())
                .unwrap_or_else(|| "unknown".into()),
        ))
    }
}
