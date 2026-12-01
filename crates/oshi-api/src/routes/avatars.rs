//! Avatars: the store, signed avatar files and the runtimes that draw
//! them. The `/v1/live2d/*` routes of before 0.16 stay as aliases.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use oshi_core::scope::{AccessLevel, Scope};
use oshi_core::{Error, feature};
use oshi_runtime::avatar::{AvatarKind, AvatarPatch};
use oshi_runtime::signing::FileKind;
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::{ApiError, ApiResult, ApiState, Auth};

fn require_admin(auth: &Auth) -> Result<(), ApiError> {
    auth.require(Scope::CharacterWrite)?;
    if !auth.0.is_admin() {
        return Err(ApiError(Error::forbidden("only admins manage avatars")));
    }
    Ok(())
}

/// Runtimes run as scripts on the novel page, so only the owner chooses them.
fn require_owner(auth: &Auth) -> Result<(), ApiError> {
    require_admin(auth)?;
    if auth.0.level < AccessLevel::Owner {
        return Err(ApiError(Error::forbidden(
            "only the owner installs runtimes",
        )));
    }
    Ok(())
}

fn too_large(what: &str, max: u64) -> Response {
    let body = json!({ "error": {
        "kind": "invalid_input",
        "message": format!("{what} is larger than {} MB", max >> 20),
    }});
    (StatusCode::PAYLOAD_TOO_LARGE, Json(body)).into_response()
}

pub(crate) async fn read_body(headers: &HeaderMap, body: Body, max: u64) -> Option<Vec<u8>> {
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > max) {
        return None;
    }
    axum::body::to_bytes(body, max as usize)
        .await
        .ok()
        .map(|b| b.to_vec())
}

fn listing(s: &ApiState, only: Option<AvatarKind>) -> Vec<Value> {
    let active = s.engine.config().avatar.active_model().map(str::to_string);
    s.engine
        .avatars()
        .into_iter()
        .filter(|m| only.is_none_or(|k| m.kind == k))
        .map(|m| {
            let mut v = serde_json::to_value(&m).unwrap_or_default();
            v["active"] = json!(active.as_deref() == Some(m.id.as_str()));
            v
        })
        .collect()
}

pub async fn list(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    to_json(listing(&s, None))
}

/// `GET /v1/live2d/models`: Live2D avatars only, as before 0.16.
pub async fn list_live2d(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    to_json(listing(&s, Some(AvatarKind::Live2d)))
}

pub async fn get_one(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    to_json(
        s.engine
            .avatar(&id)
            .ok_or_else(|| Error::not_found(format!("avatar {id}")))?,
    )
}

#[derive(Deserialize)]
pub struct UploadQuery {
    name: Option<String>,
}

/// Raw zip body; `?name=` is the display name.
pub async fn upload(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    require_admin(&auth)?;
    let max = s.engine.avatar_max_bytes();
    let Some(bytes) = read_body(&headers, body, max).await else {
        return Ok(too_large("the archive", max));
    };
    let m = s.engine.avatar_upload(bytes, q.name.as_deref()).await?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(m).map_err(Error::from)?),
    )
        .into_response())
}

pub async fn patch(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
    Json(b): Json<AvatarPatch>,
) -> ApiResult<Json<Value>> {
    require_admin(&auth)?;
    to_json(s.engine.avatar_update(&id, b).await?)
}

#[derive(Deserialize)]
pub struct RigBody {
    /// Names per skeleton id, as the browser runtime read them.
    skeletons: std::collections::BTreeMap<String, oshi_runtime::avatar::spine::Rig>,
}

/// Names of Spine skeletons the engine cannot read itself (binary ones),
/// posted by the preview once its runtime has loaded them.
pub async fn rig(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
    Json(b): Json<RigBody>,
) -> ApiResult<Json<Value>> {
    require_admin(&auth)?;
    to_json(s.engine.avatar_set_rig(&id, b.skeletons).await?)
}

pub async fn remove(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&auth)?;
    if !s.engine.avatar_delete(&id).await? {
        return Err(ApiError(Error::not_found(format!("avatar {id}"))));
    }
    to_json(json!({ "deleted": true }))
}

/// Whether the key's user has the `avatar` feature (admins without a user do).
async fn enabled_for(s: &ApiState, auth: &Auth) -> ApiResult<bool> {
    Ok(match auth.0.user_id {
        Some(uid) => {
            let user = s
                .engine
                .db()
                .call(move |c| oshi_store::users::get(c, &uid))
                .await?;
            user.is_some_and(|u| s.engine.feature_enabled(&u, feature::AVATAR))
        }
        None => auth.0.is_admin(),
    })
}

/// The active avatar with signed URLs, whether avatars are on for the
/// key's user, and whether the runtime that draws it is installed.
pub async fn active(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    let enabled = enabled_for(&s, &auth).await?;
    let core = s.engine.cubism_core_status();
    let mut v = match s.engine.avatar_active_view("/v1/avatars/files/").await? {
        Some(a) => {
            let need = s.engine.avatar_runtime(&a.model);
            let mut v = serde_json::to_value(a).map_err(Error::from)?;
            v["runtime"] = serde_json::to_value(need).map_err(Error::from)?;
            v
        }
        None => json!({ "model": null, "runtime": null }),
    };
    v["enabled"] = json!(enabled);
    v["core"] = json!({ "installed": core.installed, "url": core.url });
    Ok(Json(v))
}

/// Any avatar with signed URLs and its runtimes, for the preview.
pub async fn view(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&auth)?;
    let a = s.engine.avatar_view(&id).await?;
    let need = s.engine.avatar_runtime(&a.model);
    let mut v = serde_json::to_value(a).map_err(Error::from)?;
    v["runtime"] = serde_json::to_value(need).map_err(Error::from)?;
    v["enabled"] = json!(true);
    v["active"] = json!(s.engine.config().avatar.active_model() == Some(id.as_str()));
    Ok(Json(v))
}

/// `GET /v1/live2d/active`: the active avatar when it is a Live2D model.
pub async fn active_live2d(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    let enabled = enabled_for(&s, &auth).await?;
    let core = s.engine.cubism_core_status();
    let live2d = s
        .engine
        .avatar_active()
        .is_some_and(|a| a.kind == AvatarKind::Live2d);
    let view = match live2d {
        true => s.engine.avatar_active_view("/v1/live2d/files/").await?,
        false => None,
    };
    let mut v = match view {
        Some(a) => serde_json::to_value(a).map_err(Error::from)?,
        None => json!({ "model": null }),
    };
    v["enabled"] = json!(enabled);
    v["core"] = json!({ "installed": core.installed, "url": "/v1/live2d/core.js" });
    Ok(Json(v))
}

/// An avatar file by signed URL. No key: runtimes fetch the files a
/// model names by relative path.
pub async fn file(
    State(s): State<ApiState>,
    Path((token, path)): Path<(String, String)>,
) -> ApiResult<Response> {
    let id = s
        .engine
        .verify_file(FileKind::Avatar, &token)
        .await
        .ok_or_else(|| Error::not_found("no such file"))?;
    let (bytes, mime) = s.engine.avatar_file(&id, &path).await?;
    let mut resp = bytes.into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    crate::file_headers(h);
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=43200"),
    );
    Ok(resp)
}

// ---- runtimes -------------------------------------------------------------------

/// Every runtime with its state.
pub async fn runtimes(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    to_json(json!({
        "cubism_core": s.engine.cubism_core_status(),
        "spine": s.engine.spine_status().await,
        "cubism2": s.engine.cubism2_status(),
    }))
}

#[derive(Deserialize)]
pub struct SpineFetchBody {
    #[serde(default)]
    accept_license: bool,
    /// `major.minor` versions; all the avatars need when left out.
    versions: Option<Vec<String>>,
}

/// Downloads the pinned Spine builds. The first call must accept the
/// Spine Runtimes License; it is remembered.
pub async fn spine_fetch(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<SpineFetchBody>,
) -> ApiResult<Json<Value>> {
    require_owner(&auth)?;
    if b.accept_license {
        s.engine.spine_accept_license().await?;
    }
    to_json(s.engine.spine_fetch(b.versions).await?)
}

#[derive(Deserialize)]
pub struct SpinePutQuery {
    #[serde(default)]
    accept_license: bool,
}

/// Raw `spine-webgl.js` of one version, for installs without internet access.
pub async fn spine_put(
    State(s): State<ApiState>,
    auth: Auth,
    Path(version): Path<String>,
    Query(q): Query<SpinePutQuery>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    require_owner(&auth)?;
    if q.accept_license {
        s.engine.spine_accept_license().await?;
    }
    if s.engine.spine_license().await.is_none() {
        return Err(ApiError(Error::invalid(format!(
            "accept the Spine Runtimes License ({}) with ?accept_license=true",
            oshi_runtime::avatar::runtimes::SPINE_LICENSE_URL
        ))));
    }
    let max = 4 << 20;
    let Some(bytes) = read_body(&headers, body, max).await else {
        return Ok(too_large("the Spine runtime", max));
    };
    let st = s.engine.spine_install(&version, bytes, None).await?;
    Ok(to_json(st)?.into_response())
}

/// Raw `live2d.min.js`: the Cubism 2 runtime, which only the owner has.
pub async fn cubism2_put(
    State(s): State<ApiState>,
    auth: Auth,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    require_owner(&auth)?;
    let max = oshi_runtime::avatar::runtimes::CUBISM2_MAX_BYTES as u64;
    let Some(bytes) = read_body(&headers, body, max).await else {
        return Ok(too_large("the Cubism 2 runtime", max));
    };
    Ok(to_json(s.engine.cubism2_install(bytes).await?)?.into_response())
}

pub async fn cubism2_status(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    to_json(s.engine.cubism2_status())
}

pub async fn cubism2_delete(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    require_admin(&auth)?;
    to_json(json!({ "deleted": s.engine.cubism2_remove().await? }))
}

pub async fn spine_delete(
    State(s): State<ApiState>,
    auth: Auth,
    Path(version): Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&auth)?;
    to_json(json!({ "deleted": s.engine.spine_remove(&version).await? }))
}

/// `/v1/avatars/runtimes/{file}`: `spine-4.2.js` and the other scripts.
pub async fn runtime_js(
    State(s): State<ApiState>,
    Path(file): Path<String>,
) -> ApiResult<Response> {
    let nf = || ApiError(Error::not_found("no such runtime"));
    let name = file.strip_suffix(".js").ok_or_else(nf)?;
    if name == "cubism-core" {
        return Ok(script(s.engine.cubism_core_bytes().await?));
    }
    if name == "cubism2" {
        return Ok(script(s.engine.cubism2_bytes().await?));
    }
    let version = name.strip_prefix("spine-").ok_or_else(nf)?;
    Ok(script(s.engine.spine_script(version).await?))
}

pub async fn core_status(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    to_json(s.engine.cubism_core_status())
}

#[derive(Deserialize)]
pub struct FetchBody {
    #[serde(default)]
    accept_license: bool,
}

/// Downloads Cubism Core from `avatar.core_url` once the owner accepts its license.
pub async fn core_fetch(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<FetchBody>,
) -> ApiResult<Json<Value>> {
    require_owner(&auth)?;
    if !b.accept_license {
        return Err(ApiError(Error::invalid(format!(
            "Cubism Core is proprietary; accept its license ({}) with accept_license: true",
            oshi_runtime::avatar::runtimes::CORE_LICENSE_URL
        ))));
    }
    to_json(s.engine.cubism_core_fetch().await?)
}

/// Raw `live2dcubismcore.min.js` body, for installs without internet access.
pub async fn core_put(
    State(s): State<ApiState>,
    auth: Auth,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    require_owner(&auth)?;
    let max = oshi_runtime::avatar::runtimes::CORE_MAX_BYTES as u64;
    let Some(bytes) = read_body(&headers, body, max).await else {
        return Ok(too_large("Cubism Core", max));
    };
    let st = s.engine.cubism_core_install(bytes, None).await?;
    Ok(to_json(st)?.into_response())
}

pub async fn core_delete(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    require_admin(&auth)?;
    to_json(json!({ "deleted": s.engine.cubism_core_remove().await? }))
}

/// A runtime script for the browser, same origin. Public: the page loads
/// it with a script tag.
pub(crate) fn script(bytes: Vec<u8>) -> Response {
    let mut resp = bytes.into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/javascript; charset=utf-8"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    resp
}

/// `/v1/live2d/core.js`, as before 0.16.
pub async fn core_js(State(s): State<ApiState>) -> ApiResult<Response> {
    Ok(script(s.engine.cubism_core_bytes().await?))
}
