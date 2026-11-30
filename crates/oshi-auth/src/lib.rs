//! API keys with access levels and scopes, and the username and password
//! logins of the web UI ([`login`]).
//!
//! Token format: `oshi_<prefix>_<secret>`. The prefix (12 hex chars) is
//! stored in clear for lookup; only the SHA-256 of the secret is stored.
//! The secret has 192 bits of entropy, so a fast hash is enough.

pub mod code;
pub mod invite;
pub mod limit;
pub mod login;
pub mod setup;

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use oshi_core::hash::sha256_hex;
use oshi_core::ids::{ApiKeyId, LoginId, UserId};
use oshi_core::scope::{AccessLevel, Scope};
use oshi_core::{Error, Result};
use oshi_store::keys;
use oshi_store::{ApiKeyRecord, Connection};
use serde::Serialize;

const TOKEN_PREFIX: &str = "oshi_";

/// Who is calling the API.
#[derive(Debug, Clone, Serialize)]
pub struct Principal {
    pub key_id: ApiKeyId,
    pub name: String,
    pub level: AccessLevel,
    pub scopes: BTreeSet<Scope>,
    /// Set for user-level keys: the only user this key may act as.
    pub user_id: Option<UserId>,
    /// Set for module keys: the module this key belongs to.
    pub module_id: Option<String>,
    /// Set for session keys: the login that signed in.
    pub login_id: Option<LoginId>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl Principal {
    pub fn has(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }

    pub fn require(&self, scope: Scope) -> Result<()> {
        if self.has(scope) {
            Ok(())
        } else {
            Err(Error::forbidden(format!("missing scope `{scope}`")))
        }
    }

    pub fn is_admin(&self) -> bool {
        self.level >= AccessLevel::Admin
    }

    /// The local CLI and tests use this to act with full rights without a key.
    pub fn system() -> Self {
        Self {
            key_id: ApiKeyId(uuid::Uuid::nil()),
            name: "system".into(),
            level: AccessLevel::Owner,
            scopes: Scope::ALL.into_iter().collect(),
            user_id: None,
            module_id: None,
            login_id: None,
            expires_at: None,
        }
    }
}

/// Request to create a key.
#[derive(Debug, Clone)]
pub struct NewKey {
    pub name: String,
    pub level: AccessLevel,
    /// Narrow the level's default scopes. `None` keeps all of them.
    pub scopes: Option<Vec<Scope>>,
    pub user_id: Option<UserId>,
    pub module_id: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl NewKey {
    pub fn new(name: impl Into<String>, level: AccessLevel) -> Self {
        Self {
            name: name.into(),
            level,
            scopes: None,
            user_id: None,
            module_id: None,
            expires_at: None,
        }
    }
}

/// A freshly created key. `token` is shown once and never stored.
#[derive(Debug, Clone, Serialize)]
pub struct IssuedKey {
    pub record: ApiKeyRecord,
    pub token: String,
}

/// `n` bytes from the operating system's random source.
pub fn random_bytes(n: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).map_err(|e| Error::internal(format!("os random source: {e}")))?;
    Ok(buf)
}

/// `n` random bytes as lowercase hex.
pub fn random_hex(n: usize) -> Result<String> {
    Ok(hex::encode(random_bytes(n)?))
}

fn hash_secret(secret: &str) -> String {
    sha256_hex(secret.as_bytes())
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Splits `oshi_<prefix>_<secret>` into its parts.
pub fn parse_token(token: &str) -> Option<(&str, &str)> {
    let rest = token.trim().strip_prefix(TOKEN_PREFIX)?;
    let (prefix, secret) = rest.split_once('_')?;
    if prefix.len() != 12 || secret.len() < 32 {
        return None;
    }
    Some((prefix, secret))
}

/// Creates a key without checking who asked. Use [`issue_by`] for API calls.
pub fn issue(c: &Connection, req: NewKey, now: DateTime<Utc>) -> Result<IssuedKey> {
    issue_with_login(c, req, None, now)
}

pub(crate) fn issue_with_login(
    c: &Connection,
    req: NewKey,
    login_id: Option<LoginId>,
    now: DateTime<Utc>,
) -> Result<IssuedKey> {
    if req.name.trim().is_empty() {
        return Err(Error::invalid("key name is empty"));
    }
    match req.level {
        AccessLevel::User if req.user_id.is_none() => {
            return Err(Error::invalid("user keys must be bound to a user"));
        }
        AccessLevel::Module if req.module_id.is_none() => {
            return Err(Error::invalid("module keys must be bound to a module"));
        }
        _ => {}
    }
    let defaults = req.level.default_scopes();
    let scopes: Vec<Scope> = match req.scopes {
        Some(s) => {
            if let Some(extra) = s.iter().find(|x| !defaults.contains(x)) {
                return Err(Error::invalid(format!(
                    "scope `{extra}` is not allowed for level `{}`",
                    req.level
                )));
            }
            let set: BTreeSet<Scope> = s.into_iter().collect();
            set.into_iter().collect()
        }
        None => defaults,
    };
    let prefix = random_hex(6)?;
    let secret = random_hex(24)?;
    let record = ApiKeyRecord {
        id: ApiKeyId::new(),
        name: req.name.trim().to_string(),
        prefix: prefix.clone(),
        hash: hash_secret(&secret),
        level: req.level,
        scopes,
        user_id: req.user_id,
        module_id: req.module_id,
        login_id,
        created_at: now,
        last_used_at: None,
        expires_at: req.expires_at,
        revoked_at: None,
    };
    keys::insert(c, &record)?;
    Ok(IssuedKey {
        token: format!("{TOKEN_PREFIX}{prefix}_{secret}"),
        record,
    })
}

/// Creates a key on behalf of `issuer`. Nobody can mint a key with a
/// higher level or more scopes than their own.
pub fn issue_by(
    c: &Connection,
    issuer: &Principal,
    req: NewKey,
    now: DateTime<Utc>,
) -> Result<IssuedKey> {
    issuer.require(Scope::KeysManage)?;
    if req.level > issuer.level {
        return Err(Error::forbidden(format!(
            "a `{}` key cannot create `{}` keys",
            issuer.level, req.level
        )));
    }
    let wanted = req
        .scopes
        .clone()
        .unwrap_or_else(|| req.level.default_scopes());
    if let Some(s) = wanted.iter().find(|s| !issuer.has(**s)) {
        return Err(Error::forbidden(format!(
            "cannot grant scope `{s}` you do not have"
        )));
    }
    issue(c, req, now)
}

/// Checks a token and returns the caller. Updates `last_used_at` at most
/// once a minute per key.
pub fn verify(c: &Connection, token: &str, now: DateTime<Utc>) -> Result<Principal> {
    let (prefix, secret) =
        parse_token(token).ok_or_else(|| Error::unauthorized("malformed API key"))?;
    let rec = keys::by_prefix(c, prefix)?.ok_or_else(|| Error::unauthorized("unknown API key"))?;
    if !constant_time_eq(rec.hash.as_bytes(), hash_secret(secret).as_bytes()) {
        return Err(Error::unauthorized("invalid API key"));
    }
    if rec.revoked_at.is_some() {
        return Err(Error::unauthorized("API key revoked"));
    }
    if rec.expires_at.is_some_and(|e| e <= now) {
        return Err(Error::unauthorized("API key expired"));
    }
    if rec
        .last_used_at
        .is_none_or(|t| (now - t).num_seconds() >= 60)
    {
        keys::touch(c, &rec.id, now)?;
    }
    Ok(Principal {
        key_id: rec.id,
        name: rec.name,
        level: rec.level,
        scopes: rec.scopes.into_iter().collect(),
        user_id: rec.user_id,
        module_id: rec.module_id,
        login_id: rec.login_id,
        expires_at: rec.expires_at,
    })
}

/// Revokes a key on behalf of `issuer`. Admins cannot revoke owner keys.
pub fn revoke_by(
    c: &Connection,
    issuer: &Principal,
    id: &ApiKeyId,
    now: DateTime<Utc>,
) -> Result<bool> {
    issuer.require(Scope::KeysManage)?;
    let rec = keys::get(c, id)?.ok_or_else(|| Error::not_found(format!("key {id}")))?;
    if rec.level > issuer.level {
        return Err(Error::forbidden("cannot revoke a key with a higher level"));
    }
    keys::revoke(c, id, now)
}
