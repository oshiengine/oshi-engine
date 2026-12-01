use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, Utc};
use oshi_auth::NewKey;
use oshi_core::Error;
use oshi_core::ids::{ApiKeyId, UserId};
use oshi_core::platform::Platform;
use oshi_core::scope::{AccessLevel, Scope};
use oshi_core::user::{Identity, User, UserRole};
use oshi_store::users;
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::{ApiError, ApiResult, ApiState, Auth};

/// User keys may read their own user; everything else needs `users:*`.
fn can_read(auth: &Auth, id: &UserId) -> Result<(), ApiError> {
    if auth.0.user_id.as_ref() == Some(id) || auth.0.has(Scope::UsersRead) {
        Ok(())
    } else {
        Err(ApiError(Error::forbidden("missing scope `users:read`")))
    }
}

async fn load_user(s: &ApiState, id: UserId) -> ApiResult<User> {
    Ok(s.engine
        .db()
        .call(move |c| users::get(c, &id))
        .await?
        .ok_or_else(|| Error::not_found(format!("user {id}")))?)
}

pub async fn list_users(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersRead)?;
    let list = s.engine.db().call(|c| users::list(c)).await?;
    let mut presence = s.engine.people_presence(None);
    let mut out = Vec::new();
    for u in list {
        let id = u.id;
        let identities = s
            .engine
            .db()
            .call(move |c| users::identities(c, &id))
            .await?;
        let features = s.engine.features_of(&u);
        let presence = presence.remove(&id).unwrap_or_default();
        out.push(json!({ "user": u, "identities": identities, "features": features, "presence": presence }));
    }
    to_json(out)
}

#[derive(Deserialize)]
pub struct NewUser {
    display_name: String,
    #[serde(default)]
    role: Option<UserRole>,
    #[serde(default)]
    locale: Option<String>,
    #[serde(default)]
    timezone: Option<String>,
}

pub async fn create_user(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<NewUser>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersWrite)?;
    let role = b.role.unwrap_or_default();
    if role == UserRole::Owner && auth.0.level < AccessLevel::Owner {
        return Err(ApiError(Error::forbidden(
            "only the owner can create owners",
        )));
    }
    if b.display_name.trim().is_empty() {
        return Err(ApiError(Error::invalid("display_name is empty")));
    }
    if let Some(tz) = &b.timezone
        && tz.parse::<chrono_tz::Tz>().is_err()
    {
        return Err(ApiError(Error::invalid(format!(
            "unknown time zone `{tz}`"
        ))));
    }
    let u = User {
        id: UserId::new(),
        display_name: b.display_name.trim().to_string(),
        role,
        locale: b.locale.unwrap_or_else(|| s.engine.config().locale.default),
        timezone: b.timezone,
        enabled: true,
        created_at: s.engine.now(),
        features: Default::default(),
    };
    let stored = u.clone();
    s.engine
        .db()
        .call(move |c| users::create(c, &stored))
        .await?;
    to_json(u)
}

pub async fn get_user(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<UserId>,
) -> ApiResult<Json<Value>> {
    can_read(&auth, &id)?;
    let u = load_user(&s, id).await?;
    let identities = s
        .engine
        .db()
        .call(move |c| users::identities(c, &id))
        .await?;
    let features = s.engine.features_of(&u);
    // A user key reads only its own user, so it sees only its own presence.
    let presence = s.engine.presence_of(id);
    let whereabouts = s.engine.whereabouts(id).await;
    to_json(json!({
        "user": u, "identities": identities, "features": features,
        "presence": presence, "whereabouts": whereabouts,
    }))
}

#[derive(Deserialize)]
pub struct PatchUser {
    display_name: Option<String>,
    role: Option<UserRole>,
    locale: Option<String>,
    timezone: Option<Option<String>>,
    enabled: Option<bool>,
}

pub async fn update_user(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<UserId>,
    Json(b): Json<PatchUser>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersWrite)?;
    let mut u = load_user(&s, id).await?;
    if (u.role == UserRole::Owner || b.role == Some(UserRole::Owner))
        && auth.0.level < AccessLevel::Owner
    {
        return Err(ApiError(Error::forbidden(
            "only the owner can change owners",
        )));
    }
    if let Some(n) = b
        .display_name
        .map(|n| oshi_core::text::clean_name(&n))
        .filter(|n| !n.is_empty())
    {
        u.display_name = n;
    }
    if let Some(r) = b.role {
        u.role = r;
    }
    if let Some(l) = b.locale {
        u.locale = l;
    }
    if let Some(tz) = b.timezone {
        if let Some(t) = &tz
            && t.parse::<chrono_tz::Tz>().is_err()
        {
            return Err(ApiError(Error::invalid(format!("unknown time zone `{t}`"))));
        }
        u.timezone = tz;
    }
    if let Some(e) = b.enabled {
        u.enabled = e;
    }
    let stored = u.clone();
    s.engine
        .db()
        .call(move |c| users::update(c, &stored))
        .await?;
    // Keys re-read whether their user is turned off.
    s.auth_cache.clear();
    to_json(u)
}

#[derive(Deserialize)]
pub struct DeleteQuery {
    /// Keep their contact as someone she knows who is not a user.
    #[serde(default)]
    keep_contact: bool,
}

pub async fn delete_user(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<UserId>,
    Query(q): Query<DeleteQuery>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersWrite)?;
    let u = load_user(&s, id).await?;
    if u.role == UserRole::Owner {
        return Err(ApiError(Error::forbidden("the owner cannot be deleted")));
    }
    let removed = s.engine.delete_user_with(id, q.keep_contact).await?;
    s.auth_cache.clear();
    to_json(json!({ "deleted": true, "removed": removed, "kept_contact": q.keep_contact }))
}

/// Only the owner changes which accounts are the owner's: an admin who
/// could would sign in elsewhere as the owner.
fn owner_accounts(auth: &Auth, u: &User) -> ApiResult<()> {
    if u.role == UserRole::Owner && auth.0.level < AccessLevel::Owner {
        return Err(ApiError(Error::forbidden(
            "only the owner can change the owner's accounts",
        )));
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct LinkBody {
    platform: String,
    external_id: String,
    display_name: Option<String>,
    username: Option<String>,
}

pub async fn link_identity(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<UserId>,
    Json(b): Json<LinkBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersWrite)?;
    let target = load_user(&s, id).await?;
    owner_accounts(&auth, &target)?;
    let ident = Identity {
        platform: Platform::new(b.platform),
        external_id: b.external_id.trim().to_string(),
        user_id: id,
        display_name: b.display_name,
        username: b.username,
    };
    let (platform, ext) = (ident.platform.clone(), ident.external_id.clone());
    let prev = s
        .engine
        .db()
        .call(move |c| users::find_by_identity(c, &platform, &ext))
        .await?;
    if let Some(prev) = &prev {
        owner_accounts(&auth, prev)?;
    }
    let stored = ident.clone();
    s.engine
        .db()
        .call(move |c| users::link_identity(c, &stored))
        .await?;
    to_json(ident)
}

/// A one-time code that links a platform account to this user. User keys
/// may ask for their own user.
pub async fn create_link_code(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<UserId>,
) -> ApiResult<Json<Value>> {
    let own = auth.0.level == AccessLevel::User && auth.0.user_id == Some(id);
    if !own {
        auth.require(Scope::UsersWrite)?;
        owner_accounts(&auth, &load_user(&s, id).await?)?;
    }
    to_json(s.engine.create_link_code(id).await?)
}

pub async fn unlink_identity(
    State(s): State<ApiState>,
    auth: Auth,
    Path((id, platform, external)): Path<(UserId, String, String)>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersWrite)?;
    owner_accounts(&auth, &load_user(&s, id).await?)?;
    let p = Platform::new(platform);
    // Only an account of this user.
    let removed = s
        .engine
        .db()
        .call(move |c| match users::find_by_identity(c, &p, &external)? {
            Some(u) if u.id == id => users::unlink_identity(c, &p, &external),
            _ => Ok(false),
        })
        .await?;
    to_json(json!({ "removed": removed }))
}

pub async fn features(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<UserId>,
) -> ApiResult<Json<Value>> {
    can_read(&auth, &id)?;
    let u = load_user(&s, id).await?;
    let list: Vec<Value> = s
        .engine
        .features_of(&u)
        .into_iter()
        .map(|(name, on)| json!({ "feature": name, "enabled": on, "overridden": oshi_core::feature::names_of(&name).iter().any(|n| u.features.contains_key(*n)) }))
        .collect();
    to_json(list)
}

#[derive(Deserialize)]
pub struct FeatureBody {
    /// `null` removes the override.
    enabled: Option<bool>,
}

pub async fn set_feature(
    State(s): State<ApiState>,
    auth: Auth,
    Path((id, feature)): Path<(UserId, String)>,
    Json(b): Json<FeatureBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersWrite)?;
    load_user(&s, id).await?;
    // Stored under the current name (`avatar` for `live2d`); an override
    // under an old name goes, so the two cannot disagree.
    let feature = oshi_core::feature::canonical(&feature).to_string();
    let f = feature.clone();
    s.engine
        .db()
        .call(move |c| {
            for old in oshi_core::feature::names_of(&f).into_iter().skip(1) {
                users::set_feature(c, &id, old, None)?;
            }
            users::set_feature(c, &id, &f, b.enabled)
        })
        .await?;
    let u = load_user(&s, id).await?;
    to_json(json!({ "feature": feature, "enabled": s.engine.feature_enabled(&u, &feature) }))
}

pub async fn relationship(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<UserId>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersRead)?;
    let r = s
        .engine
        .db()
        .call(move |c| users::relationship(c, &id))
        .await?;
    to_json(json!({ "relationship": r, "preference": r.preference() }))
}

#[derive(Deserialize)]
pub struct RelPatch {
    /// Manual nudge for reply priority, -1..1.
    priority_bias: Option<f32>,
}

pub async fn patch_relationship(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<UserId>,
    Json(b): Json<RelPatch>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersWrite)?;
    let r = s
        .engine
        .db()
        .call(move |c| {
            let mut r = users::relationship(c, &id)?;
            if let Some(p) = b.priority_bias {
                r.priority_bias = p.clamp(-1.0, 1.0);
            }
            users::upsert_relationship(c, &r)?;
            Ok(r)
        })
        .await?;
    to_json(r)
}

pub async fn get_profile(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<UserId>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::MemoryRead)?;
    to_json(json!({ "text": s.engine.user_profile(&id).await? }))
}

#[derive(Deserialize)]
pub struct TextBody {
    pub text: String,
}

pub async fn put_profile(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<UserId>,
    Json(b): Json<TextBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::MemoryWrite)?;
    load_user(&s, id).await?;
    to_json(json!({ "text": s.engine.set_user_profile(&id, &b.text).await? }))
}

pub async fn list_keys(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::KeysManage)?;
    let keys = s.engine.db().call(|c| oshi_store::keys::list(c)).await?;
    to_json(keys)
}

/// `GET /v1/scopes`: every scope, and the default scopes of each level.
pub async fn scopes(auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::KeysManage)?;
    let levels: serde_json::Map<String, Value> = AccessLevel::ALL
        .into_iter()
        .map(|l| (l.as_str().to_string(), json!(l.default_scopes())))
        .collect();
    Ok(Json(json!({ "scopes": Scope::ALL, "levels": levels })))
}

#[derive(Deserialize)]
pub struct KeyBody {
    name: String,
    level: AccessLevel,
    scopes: Option<Vec<Scope>>,
    user_id: Option<UserId>,
    module_id: Option<String>,
    expires_at: Option<DateTime<Utc>>,
}

pub async fn create_key(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<KeyBody>,
) -> ApiResult<Json<Value>> {
    let issuer = auth.0.clone();
    let now = s.engine.now();
    let req = NewKey {
        name: b.name,
        level: b.level,
        scopes: b.scopes,
        user_id: b.user_id,
        module_id: b.module_id,
        expires_at: b.expires_at,
    };
    let issued = s
        .engine
        .db()
        .call(move |c| oshi_auth::issue_by(c, &issuer, req, now))
        .await?;
    to_json(issued)
}

pub async fn revoke_key(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ApiKeyId>,
) -> ApiResult<Json<Value>> {
    let issuer = auth.0.clone();
    let now = s.engine.now();
    let revoked = s
        .engine
        .db()
        .call(move |c| oshi_auth::revoke_by(c, &issuer, &id, now))
        .await?;
    s.auth_cache.clear();
    to_json(json!({ "revoked": revoked }))
}
