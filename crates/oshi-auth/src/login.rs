//! Username and password logins for the web UI.
//!
//! Passwords are hashed with argon2id and its default parameters. Hashing
//! is slow on purpose, so callers run it outside the database lock. A
//! successful login hands out a session: an ordinary API key with the
//! login's level and its default scopes, bound to the login's user, that
//! expires after `auth.session_days`.

use std::sync::OnceLock;

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use chrono::{DateTime, Duration, Utc};
use oshi_core::ids::{LoginId, UserId};
use oshi_core::scope::AccessLevel;
use oshi_core::{Error, Result};
use oshi_store::{Connection, LoginRecord, keys, logins, users};

use crate::{IssuedKey, NewKey, Principal, issue_with_login};

/// Shortest password the API accepts. The CLI may set shorter ones.
pub const MIN_PASSWORD_LEN: usize = 8;
/// Longer input is refused so hashing stays cheap to reject.
pub const MAX_PASSWORD_LEN: usize = 1024;
pub const MAX_USERNAME_LEN: usize = 64;

/// A username: 1 to 64 ASCII letters, digits, `.`, `_`, `-` or `@`.
pub fn check_username(name: &str) -> Result<String> {
    let n = name.trim();
    let ok = !n.is_empty()
        && n.len() <= MAX_USERNAME_LEN
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c));
    if ok {
        Ok(n.to_string())
    } else {
        Err(Error::invalid(format!(
            "a username has 1 to {MAX_USERNAME_LEN} letters, digits, `.`, `_`, `-` or `@`"
        )))
    }
}

/// A password of at least `min_len` characters.
pub fn check_password(password: &str, min_len: usize) -> Result<()> {
    let min = min_len.max(1);
    if password.chars().count() < min {
        return Err(Error::invalid(format!(
            "the password needs at least {min} characters"
        )));
    }
    if password.len() > MAX_PASSWORD_LEN {
        return Err(Error::invalid(format!(
            "the password is longer than {MAX_PASSWORD_LEN} bytes"
        )));
    }
    Ok(())
}

/// argon2id hash in PHC format (`$argon2id$v=19$...`).
pub fn hash_password(password: &str) -> Result<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| Error::internal(format!("password hash: {e}")))
}

pub fn verify_password(hash: &str, password: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(h) => Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok(),
        Err(_) => false,
    }
}

/// Takes about as long as a real check. Used for unknown usernames so
/// the answer time does not tell which names exist.
pub fn verify_dummy(password: &str) {
    static DUMMY: OnceLock<String> = OnceLock::new();
    let hash = DUMMY.get_or_init(|| hash_password("oshi-dummy-password").unwrap_or_default());
    let _ = verify_password(hash, password);
}

/// Nobody creates or changes a login above their own level.
pub fn check_level(issuer: &Principal, level: AccessLevel) -> Result<()> {
    if level > issuer.level {
        return Err(Error::forbidden(format!(
            "a `{}` key cannot manage `{level}` logins",
            issuer.level
        )));
    }
    Ok(())
}

/// The user a login with `level` acts as. Owner logins without one are
/// bound to the owner user; user logins need one.
pub fn resolve_user(
    c: &Connection,
    level: AccessLevel,
    user_id: Option<UserId>,
) -> Result<Option<UserId>> {
    if level == AccessLevel::Module {
        return Err(Error::invalid("logins cannot have the `module` level"));
    }
    match user_id {
        Some(id) => {
            users::get(c, &id)?.ok_or_else(|| Error::not_found(format!("user {id}")))?;
            Ok(Some(id))
        }
        None if level == AccessLevel::User => {
            Err(Error::invalid("`user` logins must be bound to a user"))
        }
        None if level == AccessLevel::Owner => Ok(users::owner(c)?.map(|u| u.id)),
        None => Ok(None),
    }
}

/// Creates a login from a password hash made with [`hash_password`].
pub fn create(
    c: &Connection,
    username: &str,
    password_hash: String,
    level: AccessLevel,
    user_id: Option<UserId>,
    now: DateTime<Utc>,
) -> Result<LoginRecord> {
    let username = check_username(username)?;
    let user_id = resolve_user(c, level, user_id)?;
    if logins::by_username(c, &username)?.is_some() {
        return Err(Error::conflict(format!(
            "the username `{username}` is taken"
        )));
    }
    let rec = LoginRecord {
        id: LoginId::new(),
        username,
        password_hash,
        user_id,
        level,
        created_at: now,
        last_login_at: None,
        disabled: false,
    };
    logins::insert(c, &rec)?;
    Ok(rec)
}

/// Hands out a session key for `login`, valid for `days`, and drops its
/// expired and revoked sessions.
pub fn issue_session(
    c: &Connection,
    login: &LoginRecord,
    days: u32,
    now: DateTime<Utc>,
) -> Result<IssuedKey> {
    keys::prune_for_login(c, &login.id, now)?;
    let mut req = NewKey::new(format!("session {}", login.username), login.level);
    req.user_id = login.user_id;
    req.expires_at = Some(now + Duration::days(days.max(1) as i64));
    let issued = issue_with_login(c, req, Some(login.id), now)?;
    logins::touch(c, &login.id, now)?;
    Ok(issued)
}
