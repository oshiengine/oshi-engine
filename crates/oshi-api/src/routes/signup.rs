//! Signing up from the web chat, and the invite codes admins hand out.

use axum::Json;
use axum::extract::{Path, State};
use oshi_auth::invite;
use oshi_auth::login::{self, MAX_PASSWORD_LEN, MIN_PASSWORD_LEN};
use oshi_core::Error;
use oshi_core::config::SignupMode;
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::ids::UserId;
use oshi_core::scope::Scope;
use oshi_store::invites;
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth::{check_limits, hash, ip_key, limits, record_failure, session_json};
use crate::auth::ClientIp;
use crate::{ApiError, ApiResult, ApiState, Auth};

/// `GET /v1/auth/signup`: whether people can sign up here. Public.
pub async fn status(State(s): State<ApiState>) -> Json<Value> {
    let mode = s.engine.config().auth.signup;
    Json(json!({ "mode": mode.as_str(), "min_password": MIN_PASSWORD_LEN }))
}

#[derive(Deserialize)]
pub struct SignupBody {
    username: String,
    password: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    invite: Option<String>,
}

/// `POST /v1/auth/signup`: creates a `user` login and signs it in.
/// Public; failures count like failed logins.
pub async fn signup(
    State(s): State<ApiState>,
    ClientIp(ip): ClientIp,
    Json(b): Json<SignupBody>,
) -> ApiResult<Json<Value>> {
    let l = limits(&s);
    let ik = ip_key(&ip);
    check_limits(&s, &[&ik], &l)?;
    let cfg = s.engine.config();
    if cfg.auth.signup == SignupMode::Off {
        return Err(ApiError(Error::forbidden("sign-up is closed")));
    }
    let username = login::check_username(&b.username)?;
    if b.password.len() > MAX_PASSWORD_LEN {
        return Err(ApiError(Error::invalid("password is too long")));
    }
    login::check_password(&b.password, MIN_PASSWORD_LEN)?;
    let now = s.engine.now();
    // Invite and mode first: hashing is the expensive part.
    let (mode, unknown, code) = (cfg.auth.signup, cfg.users.unknown_users, b.invite.clone());
    let pre = s
        .engine
        .db()
        .call(move |c| invite::precheck(c, mode, unknown, code.as_deref(), now))
        .await;
    if let Err(e) = pre {
        if e.kind == oshi_core::ErrorKind::Forbidden {
            record_failure(&s, &[&ik], &l);
        }
        return Err(ApiError(e));
    }
    let hashed = hash(b.password).await?;
    let (mode, unknown, locale, days) = (
        cfg.auth.signup,
        cfg.users.unknown_users,
        cfg.locale.default.clone(),
        l.session_days,
    );
    let display = b.display_name.unwrap_or_default();
    let code = b.invite;
    let result = s
        .engine
        .db()
        .call(move |c| {
            let tx = c
                .unchecked_transaction()
                .map_err(|e| Error::internal(e.to_string()))?;
            let up = invite::signup(
                &tx,
                mode,
                unknown,
                code.as_deref(),
                &username,
                hashed,
                &display,
                &locale,
                now,
            )?;
            let issued = login::issue_session(&tx, &up.login, days, now)?;
            tx.commit().map_err(|e| Error::internal(e.to_string()))?;
            Ok((up, issued))
        })
        .await;
    let (up, issued) = match result {
        Ok(r) => r,
        Err(e) => {
            // Wrong invite codes count like wrong passwords.
            if e.kind == oshi_core::ErrorKind::Forbidden {
                record_failure(&s, &[&ik], &l);
            }
            return Err(ApiError(e));
        }
    };
    if up.pending {
        s.engine.events().publish(
            Audience::Admin,
            EngineEvent::ModuleStatus {
                module_id: "users".into(),
                status: "pending_user".into(),
                detail: Some(format!("{} ({})", up.user.display_name, up.user.id)),
            },
        );
    }
    tracing::info!(username = %up.login.username, user = %up.user.id, "signed up");
    let Json(mut v) = session_json(&issued, &up.login);
    v["pending"] = json!(up.pending);
    v["display_name"] = json!(up.user.display_name);
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct InviteBody {
    /// Sign the person in as this existing user (e.g. someone she knows
    /// from Telegram). None creates a new member.
    #[serde(default)]
    user_id: Option<UserId>,
    #[serde(default)]
    note: String,
}

/// `POST /v1/auth/invites` (users:write): a code shown once.
pub async fn create_invite(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<InviteBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersWrite)?;
    let now = s.engine.now();
    let days = s.engine.config().auth.invite_days;
    let by = Some(auth.0.key_id.to_string());
    let (inv, code) = s
        .engine
        .db()
        .call(move |c| invite::create(c, b.user_id, &b.note, by, days, now))
        .await?;
    let mut v = serde_json::to_value(&inv).map_err(Error::from)?;
    v["code"] = json!(code);
    v["url"] = json!(signup_url(&s, &code));
    Ok(Json(v))
}

/// Where the web chat opens its sign-up with the code filled in.
fn signup_url(s: &ApiState, code: &str) -> Option<String> {
    let cfg = s.engine.server_config();
    let chat = s
        .modules
        .ui_parts()
        .into_iter()
        .find(|p| p.part == "chat")?;
    let (url, _) = crate::ui::part_url(&cfg, &chat);
    Some(format!("{url}#signup/{code}"))
}

/// `GET /v1/auth/invites` (users:read).
pub async fn list_invites(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersRead)?;
    let list = s.engine.db().call(|c| invites::list(c)).await?;
    Ok(Json(serde_json::to_value(list).map_err(Error::from)?))
}

/// `DELETE /v1/auth/invites/{id}` (users:write).
pub async fn delete_invite(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersWrite)?;
    let deleted = s.engine.db().call(move |c| invites::delete(c, &id)).await?;
    Ok(Json(json!({ "deleted": deleted })))
}
