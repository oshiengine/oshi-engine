//! Username and password logins for the web UI, and the first-start setup
//! that creates the owner login.
//!
//! A login hands out a session: an ordinary API key with the login's
//! level, bound to its user, expiring after `auth.session_days`. Failed
//! attempts are counted per username and per client address; after
//! `auth.max_failed_logins` within `auth.failed_login_window_minutes`
//! further attempts get 429 until the window has passed.

use axum::Json;
use axum::extract::{Path, State};
use chrono::Duration;
use oshi_auth::login::{self, MAX_PASSWORD_LEN, MIN_PASSWORD_LEN};
use oshi_auth::{IssuedKey, setup};
use oshi_core::Error;
use oshi_core::ids::{LoginId, UserId};
use oshi_core::scope::{AccessLevel, Scope};
use oshi_store::{LoginRecord, keys, logins, users};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::ClientIp;
use crate::{ApiError, ApiResult, ApiState, Auth};

fn to_json<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(serde_json::to_value(v).map_err(Error::from)?))
}

pub(crate) fn session_json(k: &IssuedKey, l: &LoginRecord) -> Json<Value> {
    Json(json!({
        "token": k.token,
        "key_id": k.record.id,
        "expires_at": k.record.expires_at,
        "level": k.record.level,
        "scopes": k.record.scopes,
        "user_id": k.record.user_id,
        "login_id": l.id,
        "username": l.username,
    }))
}

fn log_setup_code(code: &str) {
    tracing::warn!("{}", oshi_i18n::ta("engine-setup-code", &[("code", code)]));
}

/// Creates the setup code while no login exists and logs it. The daemon
/// calls this at start.
pub async fn prepare_setup(s: &ApiState) -> oshi_core::Result<Option<String>> {
    let path = s.engine.paths().setup_code();
    let code = s.engine.db().call(move |c| setup::ensure(c, &path)).await?;
    if let Some(c) = &code {
        log_setup_code(c);
    }
    Ok(code)
}

/// Like [`prepare_setup`], logging only a code made just now.
async fn ensure_setup_code(s: &ApiState) -> oshi_core::Result<bool> {
    let path = s.engine.paths().setup_code();
    let had = setup::read(&path).is_some();
    let code = s.engine.db().call(move |c| setup::ensure(c, &path)).await?;
    if let Some(c) = &code
        && !had
    {
        log_setup_code(c);
    }
    Ok(code.is_some())
}

/// Limits from the live config.
pub(crate) struct Limits {
    max: u32,
    window: Duration,
    pub(crate) session_days: u32,
}

pub(crate) fn limits(s: &ApiState) -> Limits {
    let a = s.engine.config().auth;
    Limits {
        max: a.max_failed_logins.max(1),
        window: Duration::minutes(a.failed_login_window_minutes.max(1) as i64),
        session_days: a.session_days.max(1),
    }
}

fn user_key(name: &str) -> String {
    format!("user:{}", name.trim().to_ascii_lowercase())
}

pub(crate) fn ip_key(ip: &str) -> String {
    format!("ip:{ip}")
}

/// 429 while any of `keys` has too many recent failures.
pub(crate) fn check_limits(s: &ApiState, keys: &[&str], l: &Limits) -> ApiResult<()> {
    let now = s.engine.now();
    for k in keys {
        if let Some(secs) = s.limiter.blocked_for(k, l.max, l.window, now) {
            let minutes = (secs + 59) / 60;
            return Err(ApiError(Error::rate_limited(format!(
                "too many failed attempts, try again in {minutes} min"
            ))));
        }
    }
    Ok(())
}

pub(crate) fn record_failure(s: &ApiState, keys: &[&str], l: &Limits) {
    let now = s.engine.now();
    for k in keys {
        s.limiter.fail(k, l.window, now);
    }
}

/// Each argon2 run takes about 19 MiB, so only a few run at once; the
/// rest wait their turn, up to [`HASH_WAIT`].
fn hash_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SLOTS.get_or_init(|| {
        let cpus = std::thread::available_parallelism().map_or(2, |n| n.get());
        tokio::sync::Semaphore::new(cpus.clamp(2, 8))
    })
}

const HASH_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// Runs `f` (an argon2 call) off the async threads, in a free slot.
async fn in_slot<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> ApiResult<T> {
    let busy = || ApiError(Error::unavailable("too many sign-ins at once, try again"));
    let permit = tokio::time::timeout(HASH_WAIT, hash_slots().acquire())
        .await
        .map_err(|_| busy())?
        .map_err(|_| busy())?;
    let out = tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::internal(format!("hash task: {e}")))?;
    drop(permit);
    Ok(out)
}

/// Runs argon2 off the async threads.
pub(crate) async fn hash(password: String) -> ApiResult<String> {
    Ok(in_slot(move || login::hash_password(&password)).await??)
}

async fn verify(rec: Option<LoginRecord>, password: String) -> ApiResult<bool> {
    in_slot(move || match &rec {
        Some(r) => login::verify_password(&r.password_hash, &password),
        None => {
            login::verify_dummy(&password);
            false
        }
    })
    .await
}

#[derive(Deserialize)]
pub struct LoginBody {
    username: String,
    password: String,
}

/// `POST /v1/auth/login`. Public.
pub async fn login(
    State(s): State<ApiState>,
    ClientIp(ip): ClientIp,
    Json(b): Json<LoginBody>,
) -> ApiResult<Json<Value>> {
    let l = limits(&s);
    let (uk, ik) = (user_key(&b.username), ip_key(&ip));
    check_limits(&s, &[&uk, &ik], &l)?;
    // Counted as failed until the password checks out, so parallel
    // attempts cannot all slip under the limit.
    record_failure(&s, &[&uk, &ik], &l);
    let wrong = || ApiError(Error::unauthorized("wrong username or password"));
    if b.password.len() > MAX_PASSWORD_LEN {
        return Err(wrong());
    }
    let name = b.username.trim().to_string();
    let rec = s
        .engine
        .db()
        .call(move |c| logins::by_username(c, &name))
        .await?;
    if !verify(rec.clone(), b.password).await? {
        return Err(wrong());
    }
    let Some(rec) = rec else {
        return Err(wrong());
    };
    s.limiter.clear(&uk);
    s.limiter.undo(&ik);
    if rec.disabled {
        return Err(ApiError(Error::forbidden("this login is disabled")));
    }
    let now = s.engine.now();
    let days = l.session_days;
    let r = rec.clone();
    let issued = s
        .engine
        .db()
        .call(move |c| login::issue_session(c, &r, days, now))
        .await?;
    Ok(session_json(&issued, &rec))
}

/// `POST /v1/auth/logout`: revokes the calling session. Other keys are
/// left alone.
pub async fn logout(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    if auth.0.login_id.is_none() {
        return to_json(json!({ "revoked": false }));
    }
    let id = auth.0.key_id;
    let now = s.engine.now();
    let revoked = s
        .engine
        .db()
        .call(move |c| keys::revoke(c, &id, now))
        .await?;
    s.auth_cache.clear();
    to_json(json!({ "revoked": revoked }))
}

/// `GET /v1/auth/me`: who the calling key belongs to.
pub async fn me(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    let p = auth.0;
    let (uid, lid) = (p.user_id, p.login_id);
    let (user, login) = s
        .engine
        .db()
        .call(move |c| {
            let u = match uid {
                Some(id) => users::get(c, &id)?,
                None => None,
            };
            let l = match lid {
                Some(id) => logins::get(c, &id)?,
                None => None,
            };
            Ok((u, l))
        })
        .await?;
    to_json(json!({
        "key_id": p.key_id,
        "name": p.name,
        "level": p.level,
        "scopes": p.scopes,
        "user_id": p.user_id,
        "module_id": p.module_id,
        "expires_at": p.expires_at,
        "session": p.login_id.is_some(),
        "login": login.map(|l| json!({ "id": l.id, "username": l.username })),
        // `enabled` is false while a sign-up waits for approval; `features`
        // are the built-in ones in effect for this user.
        "user": user.map(|u| {
            let features: serde_json::Map<String, Value> = oshi_core::feature::BUILTIN
                .iter()
                .map(|(name, _)| (name.to_string(), json!(s.engine.feature_enabled(&u, name))))
                .collect();
            json!({ "id": u.id, "display_name": u.display_name, "role": u.role, "enabled": u.enabled, "features": features })
        }),
    }))
}

/// `GET /v1/auth/setup`: whether the owner login still has to be created.
/// Public.
pub async fn setup_status(State(s): State<ApiState>) -> ApiResult<Json<Value>> {
    let needed = ensure_setup_code(&s).await?;
    to_json(json!({ "needed": needed }))
}

#[derive(Deserialize)]
pub struct SetupBody {
    code: String,
    username: String,
    password: String,
    /// Name of the owner user when one has to be created. Defaults to the username.
    display_name: Option<String>,
}

/// `POST /v1/auth/setup`: creates the owner login, only while no login
/// exists and only with the setup code. Answers like a login.
pub async fn setup(
    State(s): State<ApiState>,
    ClientIp(ip): ClientIp,
    Json(b): Json<SetupBody>,
) -> ApiResult<Json<Value>> {
    let l = limits(&s);
    let ik = ip_key(&ip);
    check_limits(&s, &[&ik], &l)?;
    let count = s.engine.db().call(|c| logins::count(c)).await?;
    if count > 0 {
        return Err(ApiError(Error::conflict(
            "setup is done; sign in with your login",
        )));
    }
    let path = s.engine.paths().setup_code();
    if !setup::matches(&path, &b.code) {
        record_failure(&s, &[&ik], &l);
        ensure_setup_code(&s).await?;
        return Err(ApiError(Error::forbidden("wrong setup code")));
    }
    let username = login::check_username(&b.username)?;
    login::check_password(&b.password, MIN_PASSWORD_LEN)?;
    let hashed = hash(b.password).await?;
    let cfg = s.engine.config();
    let display = b
        .display_name
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| username.clone());
    let now = s.engine.now();
    let days = l.session_days;
    let (rec, issued) = s
        .engine
        .db()
        .call(move |c| {
            if logins::count(c)? > 0 {
                return Err(Error::conflict("setup is done; sign in with your login"));
            }
            let owner = users::ensure_owner(
                c,
                &display,
                &cfg.locale.default,
                Some(cfg.character.timezone.clone()),
                now,
            )?;
            let rec = login::create(
                c,
                &username,
                hashed,
                AccessLevel::Owner,
                Some(owner.id),
                now,
            )?;
            let issued = login::issue_session(c, &rec, days, now)?;
            Ok((rec, issued))
        })
        .await?;
    setup::consume(&path);
    s.limiter.clear(&ik);
    tracing::info!(username = %rec.username, "owner login created");
    Ok(session_json(&issued, &rec))
}

#[derive(Deserialize)]
pub struct PasswordBody {
    current: String,
    new: String,
}

/// `POST /v1/auth/password`: the calling session changes its own
/// password. Its other sessions are revoked.
pub async fn change_password(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<PasswordBody>,
) -> ApiResult<Json<Value>> {
    let Some(lid) = auth.0.login_id else {
        return Err(ApiError(Error::invalid(
            "only a login session can change its password",
        )));
    };
    let l = limits(&s);
    let rec = s
        .engine
        .db()
        .call(move |c| logins::get(c, &lid))
        .await?
        .ok_or_else(|| Error::not_found("login"))?;
    let uk = user_key(&rec.username);
    check_limits(&s, &[&uk], &l)?;
    if !verify(Some(rec.clone()), b.current).await? {
        record_failure(&s, &[&uk], &l);
        return Err(ApiError(Error::unauthorized("wrong current password")));
    }
    login::check_password(&b.new, MIN_PASSWORD_LEN)?;
    let mut rec = rec;
    rec.password_hash = hash(b.new).await?;
    let keep = auth.0.key_id;
    let now = s.engine.now();
    let revoked = s
        .engine
        .db()
        .call(move |c| {
            logins::update(c, &rec)?;
            keys::revoke_for_login(c, &rec.id, Some(&keep), now)
        })
        .await?;
    s.auth_cache.clear();
    to_json(json!({ "changed": true, "revoked_sessions": revoked }))
}

// ---- login management --------------------------------------------------

/// Login records with how many sessions each has open.
pub async fn list(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::KeysManage)?;
    let now = s.engine.now();
    let (list, keys) = s
        .engine
        .db()
        .call(|c| Ok((logins::list(c)?, keys::list(c)?)))
        .await?;
    let out: Vec<Value> = list
        .into_iter()
        .map(|l| {
            let open = keys
                .iter()
                .filter(|k| {
                    k.login_id == Some(l.id)
                        && k.revoked_at.is_none()
                        && k.expires_at.is_none_or(|e| e > now)
                })
                .count();
            let mut v = serde_json::to_value(&l).unwrap_or_default();
            v["sessions"] = json!(open);
            v
        })
        .collect();
    to_json(out)
}

#[derive(Deserialize)]
pub struct NewLoginBody {
    username: String,
    password: String,
    #[serde(default = "viewer")]
    level: AccessLevel,
    user_id: Option<UserId>,
    /// Owner keys only: skip the minimum length (the CLI sets the test
    /// login `admin` / `admin` this way).
    #[serde(default)]
    allow_short_password: bool,
}

fn viewer() -> AccessLevel {
    AccessLevel::Viewer
}

fn min_len(auth: &Auth, allow_short: bool) -> usize {
    if allow_short && auth.0.level == AccessLevel::Owner {
        1
    } else {
        MIN_PASSWORD_LEN
    }
}

pub async fn create(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<NewLoginBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::KeysManage)?;
    login::check_level(&auth.0, b.level)?;
    let username = login::check_username(&b.username)?;
    login::check_password(&b.password, min_len(&auth, b.allow_short_password))?;
    let hashed = hash(b.password).await?;
    let now = s.engine.now();
    let (level, user_id) = (b.level, b.user_id);
    let rec = s
        .engine
        .db()
        .call(move |c| login::create(c, &username, hashed, level, user_id, now))
        .await?;
    // The first login closes the setup.
    let path = s.engine.paths().setup_code();
    setup::consume(&path);
    to_json(rec)
}

#[derive(Deserialize)]
pub struct PatchLoginBody {
    password: Option<String>,
    disabled: Option<bool>,
    level: Option<AccessLevel>,
    /// `null` unbinds (not for `user` logins).
    #[serde(default, deserialize_with = "some")]
    user_id: Option<Option<UserId>>,
    #[serde(default)]
    allow_short_password: bool,
}

/// Tells a missing field from an explicit `null`.
fn some<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

async fn load(s: &ApiState, id: LoginId) -> ApiResult<LoginRecord> {
    Ok(s.engine
        .db()
        .call(move |c| logins::get(c, &id))
        .await?
        .ok_or_else(|| Error::not_found(format!("login {id}")))?)
}

/// Refuses to leave no enabled owner login behind.
fn keep_an_owner(all: &[LoginRecord], changed: &LoginRecord) -> oshi_core::Result<()> {
    let was_owner = all
        .iter()
        .any(|l| l.id == changed.id && l.level == AccessLevel::Owner && !l.disabled);
    let others = all
        .iter()
        .any(|l| l.id != changed.id && l.level == AccessLevel::Owner && !l.disabled);
    let still = changed.level == AccessLevel::Owner && !changed.disabled;
    if was_owner && !others && !still {
        return Err(Error::conflict("this is the last owner login"));
    }
    Ok(())
}

/// Changes a password, the level, the user or the disabled flag. A new
/// password revokes the login's other sessions; disabling it, a new level
/// or a new user revokes all of them.
pub async fn patch(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<LoginId>,
    Json(b): Json<PatchLoginBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::KeysManage)?;
    let mut rec = load(&s, id).await?;
    login::check_level(&auth.0, rec.level)?;
    let mut revoke_all = false;
    if let Some(level) = b.level
        && level != rec.level
    {
        login::check_level(&auth.0, level)?;
        rec.level = level;
        revoke_all = true;
    }
    if let Some(d) = b.disabled
        && d != rec.disabled
    {
        rec.disabled = d;
        revoke_all |= d;
    }
    let new_user = b.user_id;
    let new_password = match b.password {
        Some(p) => {
            login::check_password(&p, min_len(&auth, b.allow_short_password))?;
            Some(hash(p).await?)
        }
        None => None,
    };
    let changed_password = new_password.is_some();
    if let Some(h) = new_password {
        rec.password_hash = h;
    }
    let keep = (auth.0.login_id == Some(rec.id) && !revoke_all).then_some(auth.0.key_id);
    let now = s.engine.now();
    let rec = s
        .engine
        .db()
        .call(move |c| {
            let mut rec = rec;
            let mut revoke_all = revoke_all;
            if let Some(u) = new_user {
                let resolved = login::resolve_user(c, rec.level, u)?;
                if resolved != rec.user_id {
                    rec.user_id = resolved;
                    revoke_all = true;
                }
            } else {
                rec.user_id = login::resolve_user(c, rec.level, rec.user_id)?;
            }
            keep_an_owner(&logins::list(c)?, &rec)?;
            logins::update(c, &rec)?;
            if revoke_all {
                keys::revoke_for_login(c, &rec.id, None, now)?;
            } else if changed_password {
                keys::revoke_for_login(c, &rec.id, keep.as_ref(), now)?;
            }
            Ok(rec)
        })
        .await?;
    s.auth_cache.clear();
    to_json(rec)
}

/// Deletes a login and its sessions. With no login left, the setup opens
/// again with a new code in the log.
pub async fn remove(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<LoginId>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::KeysManage)?;
    let rec = load(&s, id).await?;
    login::check_level(&auth.0, rec.level)?;
    let deleted = s
        .engine
        .db()
        .call(move |c| {
            let mut gone = rec.clone();
            gone.disabled = true;
            keep_an_owner(&logins::list(c)?, &gone)?;
            logins::delete(c, &rec.id)
        })
        .await?;
    s.auth_cache.clear();
    ensure_setup_code(&s).await?;
    to_json(json!({ "deleted": deleted }))
}
