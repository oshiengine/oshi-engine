//! Linking a platform account to an existing user with a one-time code.
//!
//! The owner (or the user, from a client bound to them) asks for a code.
//! The person sends `/link <code>` from the platform account, usually by
//! opening the module's `link_url`. Codes are 8 characters from an
//! alphabet without look-alikes, stored as SHA-256, valid for 15 minutes
//! and usable once. Five wrong codes per account and hour lock it out for
//! the rest of that hour.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use oshi_core::ids::UserId;
use oshi_core::message::{InboundMessage, Receipt, ReceiptStatus};
use oshi_core::user::{Identity, User, UserRole};
use oshi_core::{Error, Result};
use oshi_store::{SqlResultExt, media, users};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::Engine;
use crate::media::Account;

/// Minutes a link code stays valid.
pub const LINK_CODE_MINUTES: i64 = 15;
/// Codes a user can have open at once; a new one drops the oldest.
pub const MAX_OPEN_CODES: usize = 3;
/// Wrong codes allowed per platform account and hour.
pub const MAX_LINK_FAILURES: usize = 5;
const CODE_LEN: usize = 8;
/// No 0/O, 1/I/L: easy to read and type.
const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

#[derive(Debug, Clone, Serialize)]
pub struct LinkCode {
    pub code: String,
    pub expires_at: DateTime<Utc>,
    /// Links that open each platform's chat with the code, by platform.
    pub links: BTreeMap<String, String>,
}

/// The code in a `/link <code>` message, normalized.
pub(crate) fn parse_link_command(text: &str) -> Option<String> {
    let t = text.trim();
    let head = t.get(..5)?;
    if !head.eq_ignore_ascii_case("/link") {
        return None;
    }
    let rest = &t[5..];
    // `/link@SomeBot CODE` in groups. A bare `/link` is a wrong code.
    let rest = match rest.strip_prefix('@') {
        Some(r) => r.split_once(char::is_whitespace).map_or("", |(_, c)| c),
        None if rest.is_empty() || rest.starts_with(char::is_whitespace) => rest,
        None => return None,
    };
    Some(normalize(rest))
}

fn normalize(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_ascii_uppercase()
}

fn hash_code(code: &str) -> String {
    hex::encode(Sha256::digest(normalize(code).as_bytes()))
}

fn new_code() -> Result<String> {
    // 248 = 8 * 31: bytes above it are skipped so every letter is equally likely.
    let limit = (256 / ALPHABET.len() * ALPHABET.len()) as u8;
    let mut out = String::with_capacity(CODE_LEN);
    while out.len() < CODE_LEN {
        let mut buf = [0u8; 16];
        getrandom::fill(&mut buf).map_err(|e| Error::internal(format!("os random source: {e}")))?;
        for b in buf {
            if b < limit && out.len() < CODE_LEN {
                out.push(ALPHABET[b as usize % ALPHABET.len()] as char);
            }
        }
    }
    Ok(out)
}

/// What a successful link changed.
struct Linked {
    target: User,
    /// The user the account belonged to before, if another one.
    previous: Option<UserId>,
    /// That user was a guest left without accounts and was removed.
    removed: bool,
    already: bool,
}

impl Engine {
    /// Links that open the platform chat with `code`, from the modules' `link_url`.
    pub fn link_urls(&self, code: &str) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for m in self.modules() {
            let Some(url) = m.hello.link_url.as_deref().filter(|u| u.contains("{code}")) else {
                continue;
            };
            for p in &m.hello.platforms {
                out.entry(p.to_string())
                    .or_insert_with(|| url.replace("{code}", code));
            }
        }
        out
    }

    /// A new one-time code that links a platform account to `user`.
    pub async fn create_link_code(&self, user: UserId) -> Result<LinkCode> {
        let now = self.now();
        let exists = self.inner.db.call(move |c| users::get(c, &user)).await?;
        if exists.is_none() {
            return Err(Error::not_found(format!("user {user}")));
        }
        let code = new_code()?;
        let hash = hash_code(&code);
        let expires_at = now + Duration::minutes(LINK_CODE_MINUTES);
        self.inner
            .db
            .call(move |c| media::add_link_code(c, &hash, &user, now, expires_at, MAX_OPEN_CODES))
            .await?;
        Ok(LinkCode {
            links: self.link_urls(&code),
            code,
            expires_at,
        })
    }

    fn link_locked_out(&self, key: &Account, now: DateTime<Utc>) -> bool {
        self.inner
            .media
            .link_failures
            .lock()
            .map(|mut m| {
                let list = m.entry(key.clone()).or_default();
                list.retain(|t| now - *t < Duration::hours(1));
                list.len() >= MAX_LINK_FAILURES
            })
            .unwrap_or(false)
    }

    fn note_link_failure(&self, key: Account, now: DateTime<Utc>) {
        if let Ok(mut m) = self.inner.media.link_failures.lock() {
            m.entry(key).or_default().push(now);
            // Keep the map small: forget accounts with nothing recent.
            if m.len() > 1000 {
                m.retain(|_, v| v.iter().any(|t| now - *t < Duration::hours(1)));
            }
        }
    }

    /// Handles `/link <code>`. The message itself is never stored.
    pub(crate) async fn link_with_code(&self, msg: &InboundMessage, code: &str) -> Result<Receipt> {
        let now = self.now();
        let i18n = oshi_i18n::global();
        let default_locale = self.config().locale.default;
        let key = (msg.platform.clone(), msg.sender.id.clone());
        let ignored = |notice: String, user: Option<UserId>| Receipt {
            status: ReceiptStatus::Ignored,
            chat_id: None,
            message_id: None,
            user_id: user,
            notice: Some(notice),
        };
        if self.link_locked_out(&key, now) {
            return Ok(ignored(
                i18n.t(Some(&default_locale), "engine-link-too-many"),
                None,
            ));
        }
        let hash = hash_code(code);
        let ident = Identity {
            platform: msg.platform.clone(),
            external_id: msg.sender.id.clone(),
            user_id: UserId::new(),
            display_name: msg.sender.display_name.clone(),
            username: msg.sender.username.clone(),
        };
        let linked = self
            .inner
            .db
            .call(move |c| {
                let tx = c.transaction().db()?;
                let Some(target) = media::take_link_code(&tx, &hash, now)? else {
                    tx.commit().db()?;
                    return Ok(None);
                };
                let Some(target) = users::get(&tx, &target)? else {
                    tx.commit().db()?;
                    return Ok(None);
                };
                let prev = users::find_by_identity(&tx, &ident.platform, &ident.external_id)?;
                if prev.as_ref().is_some_and(|p| p.id == target.id) {
                    tx.commit().db()?;
                    return Ok(Some(Linked {
                        target,
                        previous: None,
                        removed: false,
                        already: true,
                    }));
                }
                let mut ident = ident;
                ident.user_id = target.id;
                users::link_identity(&tx, &ident)?;
                let mut removed = false;
                if let Some(p) = &prev {
                    let orphan_guest =
                        p.role == UserRole::Guest && users::identities(&tx, &p.id)?.is_empty();
                    users::move_platform(&tx, &p.id, &target.id, &ident.platform, orphan_guest)?;
                    if orphan_guest {
                        users::delete(&tx, &p.id)?;
                        removed = true;
                    }
                }
                tx.commit().db()?;
                Ok(Some(Linked {
                    target,
                    previous: prev.map(|p| p.id),
                    removed,
                    already: false,
                }))
            })
            .await?;
        let Some(linked) = linked else {
            self.note_link_failure(key, now);
            return Ok(ignored(
                i18n.t(Some(&default_locale), "engine-link-invalid"),
                None,
            ));
        };
        if let Ok(mut m) = self.inner.media.link_failures.lock() {
            m.remove(&key);
        }
        let name = linked.target.display_name.clone();
        let locale = linked.target.locale.clone();
        if linked.already {
            return Ok(ignored(
                i18n.t_args(Some(&locale), "engine-link-already", &[("name", &name)]),
                Some(linked.target.id),
            ));
        }
        if let Some(prev) = linked.previous {
            // Open sessions follow their chat to the new user.
            if let Ok(mut sessions) = self.inner.sessions.lock() {
                for s in sessions.values_mut() {
                    if s.chat.user_id == Some(prev) && s.chat.platform == msg.platform {
                        s.chat.user_id = Some(linked.target.id);
                    }
                }
            }
            if linked.removed
                && let Err(e) = self.inner.profiles.delete(&prev)
            {
                tracing::warn!(error = %e, "could not remove the guest profile");
            }
        }
        tracing::info!(
            platform = %msg.platform,
            user = %linked.target.id,
            moved_from = ?linked.previous,
            "platform account linked with a code"
        );
        Ok(ignored(
            i18n.t_args(Some(&locale), "engine-link-done", &[("name", &name)]),
            Some(linked.target.id),
        ))
    }
}
