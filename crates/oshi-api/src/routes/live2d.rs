//! Live2D: the model store, signed model files and Cubism Core.

use std::collections::BTreeMap;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use oshi_core::scope::{AccessLevel, Scope};
use oshi_core::{Error, feature};
use oshi_runtime::signing::FileKind;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, ApiResult, ApiState, Auth};

fn to_json<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(serde_json::to_value(v).map_err(Error::from)?))
}

fn require_admin(auth: &Auth) -> Result<(), ApiError> {
    auth.require(Scope::CharacterWrite)?;
    if !auth.0.is_admin() {
        return Err(ApiError(Error::forbidden("only admins manage Live2D")));
    }
    Ok(())
}

/// Cubism Core runs as a script on the novel page, so only the owner
/// chooses it.
fn require_owner(auth: &Auth) -> Result<(), ApiError> {
    require_admin(auth)?;
    if auth.0.level < AccessLevel::Owner {
        return Err(ApiError(Error::forbidden(
            "only the owner installs Cubism Core",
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

async fn read_body(headers: &HeaderMap, body: Body, max: u64) -> Option<Vec<u8>> {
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

pub async fn list(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    let active = s.engine.config().live2d.active_model().map(str::to_string);
    let list: Vec<Value> = s
        .engine
        .live2d_models()
        .into_iter()
        .map(|m| {
            let mut v = serde_json::to_value(&m).unwrap_or_default();
            v["active"] = json!(active.as_deref() == Some(m.id.as_str()));
            v
        })
        .collect();
    to_json(list)
}

pub async fn get_one(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    to_json(
        s.engine
            .live2d_model(&id)
            .ok_or_else(|| Error::not_found(format!("live2d model {id}")))?,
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
    let max = s.engine.live2d_max_bytes();
    let Some(bytes) = read_body(&headers, body, max).await else {
        return Ok(too_large("the archive", max));
    };
    let m = s.engine.live2d_upload(bytes, q.name.as_deref()).await?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(m).map_err(Error::from)?),
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct PatchBody {
    name: Option<String>,
    /// What motions and expressions look like, for her.
    notes: Option<BTreeMap<String, String>>,
}

pub async fn patch(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
    Json(b): Json<PatchBody>,
) -> ApiResult<Json<Value>> {
    require_admin(&auth)?;
    to_json(s.engine.live2d_update(&id, b.name, b.notes).await?)
}

pub async fn remove(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&auth)?;
    if !s.engine.live2d_delete(&id).await? {
        return Err(ApiError(Error::not_found(format!("live2d model {id}"))));
    }
    to_json(json!({ "deleted": true }))
}

/// The active model with signed URLs, whether Live2D is on for the key's
/// user, and whether Cubism Core is installed.
pub async fn active(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    let enabled = match auth.0.user_id {
        Some(uid) => {
            let user = s
                .engine
                .db()
                .call(move |c| oshi_store::users::get(c, &uid))
                .await?;
            user.is_some_and(|u| s.engine.feature_enabled(&u, feature::LIVE2D))
        }
        None => auth.0.is_admin(),
    };
    let core = s.engine.live2d_core_status();
    let core = json!({ "installed": core.installed, "url": core.url });
    let mut v = match s.engine.live2d_active_view().await? {
        Some(a) => serde_json::to_value(a).map_err(Error::from)?,
        None => json!({ "model": null }),
    };
    v["enabled"] = json!(enabled);
    v["core"] = core;
    Ok(Json(v))
}

/// A model file by signed URL. No key: the Live2D loader fetches the
/// files that `model3.json` names by relative path.
pub async fn file(
    State(s): State<ApiState>,
    Path((token, path)): Path<(String, String)>,
) -> ApiResult<Response> {
    let id = s
        .engine
        .verify_file(FileKind::Live2d, &token)
        .await
        .ok_or_else(|| Error::not_found("no such file"))?;
    let (bytes, mime) = s.engine.live2d_file(&id, &path).await?;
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

pub async fn core_status(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    to_json(s.engine.live2d_core_status())
}

#[derive(Deserialize)]
pub struct FetchBody {
    #[serde(default)]
    accept_license: bool,
}

/// Downloads Cubism Core from `live2d.core_url` once the owner accepts its license.
pub async fn core_fetch(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<FetchBody>,
) -> ApiResult<Json<Value>> {
    require_owner(&auth)?;
    if !b.accept_license {
        return Err(ApiError(Error::invalid(format!(
            "Cubism Core is proprietary; accept its license ({}) with accept_license: true",
            oshi_runtime::live2d::CORE_LICENSE_URL
        ))));
    }
    to_json(s.engine.live2d_core_fetch().await?)
}

/// Raw `live2dcubismcore.min.js` body, for installs without internet access.
pub async fn core_put(
    State(s): State<ApiState>,
    auth: Auth,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    require_owner(&auth)?;
    let max = 8 << 20;
    let Some(bytes) = read_body(&headers, body, max).await else {
        return Ok(too_large("Cubism Core", max));
    };
    let st = s.engine.live2d_core_install(bytes, None).await?;
    Ok(Json(serde_json::to_value(st).map_err(Error::from)?).into_response())
}

pub async fn core_delete(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    require_admin(&auth)?;
    to_json(json!({ "deleted": s.engine.live2d_core_remove().await? }))
}

/// Cubism Core for the browser, same origin. Public: it is a runtime
/// library the page loads with a script tag.
pub async fn core_js(State(s): State<ApiState>) -> ApiResult<Response> {
    let bytes = s.engine.live2d_core_bytes().await?;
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
    Ok(resp)
}
