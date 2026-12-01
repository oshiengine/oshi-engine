//! Novel mode: scenes, where the user is, and scene backgrounds.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use oshi_core::Error;
use oshi_core::ids::UserId;
use oshi_core::scope::Scope;
use oshi_runtime::novel::SceneInput;
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::{ApiError, ApiResult, ApiState, Auth};

/// The user a novel request is about: the key's own user, or `?user=`
/// for admins.
fn novel_user(auth: &Auth, asked: Option<UserId>) -> Result<UserId, ApiError> {
    let p = &auth.0;
    match (asked, p.user_id) {
        (Some(u), _) if p.is_admin() => Ok(u),
        (Some(u), Some(mine)) if u == mine => Ok(u),
        (Some(_), _) => Err(ApiError(Error::forbidden(
            "this key can only act as its own user",
        ))),
        (None, Some(mine)) => Ok(mine),
        (None, None) => Err(ApiError(Error::invalid(
            "this key is not bound to a user; pass ?user=<id>",
        ))),
    }
}

pub async fn list(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    let mut out = Vec::new();
    for scene in s.engine.scenes() {
        out.push(s.engine.scene_out(scene).await?);
    }
    to_json(out)
}

pub async fn get_one(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    let scene = s
        .engine
        .scene(&id)
        .ok_or_else(|| Error::not_found(format!("scene {id}")))?;
    to_json(s.engine.scene_out(scene).await?)
}

pub async fn create(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<SceneInput>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    to_json(s.engine.scene_create(b).await?)
}

pub async fn update(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
    Json(b): Json<SceneInput>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    to_json(s.engine.scene_update(&id, b).await?)
}

pub async fn remove(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    if !s.engine.scene_delete(&id).await? {
        return Err(ApiError(Error::not_found(format!("scene {id}"))));
    }
    to_json(json!({ "deleted": true }))
}

#[derive(Deserialize)]
pub struct UserQuery {
    user: Option<UserId>,
}

pub async fn state(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<UserQuery>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ChatRead)?;
    let uid = novel_user(&auth, q.user)?;
    to_json(s.engine.novel_state(uid).await?)
}

#[derive(Deserialize)]
pub struct MoveBody {
    scene: String,
    user: Option<UserId>,
}

pub async fn move_to(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<MoveBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ChatSend)?;
    let uid = novel_user(&auth, b.user)?;
    to_json(s.engine.novel_move(uid, b.scene.trim()).await?)
}

#[derive(Deserialize)]
pub struct TouchBody {
    area: String,
    gesture: oshi_runtime::avatar::touch::Gesture,
    user: Option<UserId>,
}

/// The user tapped or patted her avatar.
pub async fn touch(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<TouchBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ChatSend)?;
    let uid = novel_user(&auth, b.user)?;
    to_json(s.engine.avatar_touch(uid, b.area.trim(), b.gesture).await?)
}

/// A scene background by signed URL. No key: browsers load it in `<img>`.
pub async fn background(
    State(s): State<ApiState>,
    Path(token): Path<String>,
) -> ApiResult<Response> {
    let (bytes, mime) = s.engine.background_file(&token).await?;
    let mut resp = bytes.into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&mime)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    crate::file_headers(h);
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=43200"),
    );
    Ok(resp)
}
