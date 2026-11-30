//! Invite codes and signing up from a UI part. See `auth.signup`.

use chrono::{DateTime, Duration, Utc};
use oshi_core::config::{SignupMode, UnknownUserPolicy};
use oshi_core::ids::UserId;
use oshi_core::scope::AccessLevel;
use oshi_core::user::{User, UserRole};
use oshi_core::{Error, Result};
use oshi_store::invites::{self, Invite};
use oshi_store::{Connection, LoginRecord, users};
use sha2::{Digest, Sha256};

use crate::setup::{new_code, normalize};

fn hash_code(code: &str) -> String {
    hex::encode(Sha256::digest(normalize(code).as_bytes()))
}

/// `XXXX-XXXX`, as the person types it.
pub fn display_code(code: &str) -> String {
    let c = normalize(code);
    match c.len() {
        8 => format!("{}-{}", &c[..4], &c[4..]),
        _ => c,
    }
}

/// Creates an invite valid for `days`. Returns the code, shown once.
pub fn create(
    c: &Connection,
    user_id: Option<UserId>,
    note: &str,
    created_by: Option<String>,
    days: u32,
    now: DateTime<Utc>,
) -> Result<(Invite, String)> {
    if let Some(u) = user_id {
        let user = users::get(c, &u)?.ok_or_else(|| Error::not_found(format!("user {u}")))?;
        if user.role == UserRole::Owner {
            return Err(Error::invalid("the owner signs in with their own login"));
        }
    }
    let code = new_code()?;
    let invite = Invite {
        id: uuid_like()?,
        hash: hash_code(&code),
        user_id,
        note: note.trim().chars().take(120).collect(),
        created_by,
        created_at: now,
        expires_at: now + Duration::days(days.max(1) as i64),
        used_at: None,
        login_id: None,
    };
    invites::insert(c, &invite)?;
    Ok((invite, display_code(&code)))
}

fn uuid_like() -> Result<String> {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).map_err(|e| Error::internal(format!("os random source: {e}")))?;
    Ok(hex::encode(b))
}

/// What a sign-up created.
pub struct SignedUp {
    pub login: LoginRecord,
    pub user: User,
    /// The user waits for an admin before she answers (`pending`).
    pub pending: bool,
}

/// Whether sign-up can go ahead with `code`: the same checks as
/// [`signup`], without using the invite. Run before the password is hashed.
pub fn precheck(
    c: &Connection,
    mode: SignupMode,
    unknown: UnknownUserPolicy,
    code: Option<&str>,
    now: DateTime<Utc>,
) -> Result<()> {
    open_invite(c, mode, unknown, code, now).map(|_| ())
}

fn open_invite(
    c: &Connection,
    mode: SignupMode,
    unknown: UnknownUserPolicy,
    code: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Option<invites::Invite>> {
    let invite = match (mode, code.map(str::trim).filter(|c| !c.is_empty())) {
        (SignupMode::Off, _) => return Err(Error::forbidden("sign-up is closed")),
        (_, Some(code)) => Some(
            invites::open_by_hash(c, &hash_code(code), now)?
                .ok_or_else(|| Error::forbidden("that invite code is not valid or has expired"))?,
        ),
        (SignupMode::Invite, None) => {
            return Err(Error::forbidden("sign-up needs an invite code"));
        }
        (SignupMode::Open, None) => None,
    };
    if invite.is_none() && unknown == UnknownUserPolicy::Ignore {
        return Err(Error::forbidden("sign-up is closed"));
    }
    Ok(invite)
}

/// Creates a `user` level login under `mode`. With an invite for a user
/// the login acts as that user; otherwise a new user is made, a member
/// with an invite, or what `unknown` says with open sign-up.
#[allow(clippy::too_many_arguments)]
pub fn signup(
    c: &Connection,
    mode: SignupMode,
    unknown: UnknownUserPolicy,
    code: Option<&str>,
    username: &str,
    password_hash: String,
    display_name: &str,
    locale: &str,
    now: DateTime<Utc>,
) -> Result<SignedUp> {
    let invite = open_invite(c, mode, unknown, code, now)?;
    let (user, pending) = match invite.as_ref().and_then(|i| i.user_id) {
        Some(id) => (
            users::get(c, &id)?.ok_or_else(|| Error::not_found("invited user"))?,
            false,
        ),
        None => {
            let pending = invite.is_none() && unknown == UnknownUserPolicy::Pending;
            let role = if invite.is_some() {
                UserRole::Member
            } else {
                UserRole::Guest
            };
            let name = oshi_core::text::clean_name(display_name);
            let u = User {
                id: UserId::new(),
                display_name: if name.is_empty() {
                    username.trim().to_string()
                } else {
                    name
                },
                role,
                locale: locale.to_string(),
                timezone: None,
                enabled: !pending,
                created_at: now,
                features: Default::default(),
            };
            users::create(c, &u)?;
            (u, pending)
        }
    };
    let login = crate::login::create(
        c,
        username,
        password_hash,
        AccessLevel::User,
        Some(user.id),
        now,
    )?;
    if let Some(i) = &invite
        && !invites::mark_used(c, &i.id, &login.id, now)?
    {
        return Err(Error::conflict("that invite code was just used"));
    }
    Ok(SignedUp {
        login,
        user,
        pending,
    })
}
