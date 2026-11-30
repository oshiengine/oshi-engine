//! `POST /v1/media`, `GET /v1/media/{id}` and her photo album.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use oshi_core::Error;
use oshi_core::ids::MediaId;
use oshi_core::scope::{AccessLevel, Scope};
use oshi_store::MediaOwner;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, ApiResult, ApiState, Auth};

fn to_json<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(serde_json::to_value(v).map_err(Error::from)?))
}

fn too_large(max: u64) -> Response {
    let body = json!({ "error": {
        "kind": "invalid_input",
        "message": format!("file is larger than {} MB (media.max_upload_mb)", max >> 20),
    }});
    (StatusCode::PAYLOAD_TOO_LARGE, Json(body)).into_response()
}

fn content_type(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

/// Reads a raw upload, up to `media.max_upload_mb`. The error is that limit.
async fn read_upload(s: &ApiState, headers: &HeaderMap, body: Body) -> Result<Vec<u8>, u64> {
    let max = s.engine.max_upload_bytes();
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > max) {
        return Err(max);
    }
    axum::body::to_bytes(body, max as usize)
        .await
        .map(|b| b.to_vec())
        .map_err(|_| max)
}

#[derive(Deserialize)]
pub struct UploadQuery {
    name: Option<String>,
}

/// Raw file body; `Content-Type` is the claimed type, `?name=` the file name.
pub async fn upload(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<UploadQuery>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    auth.require(Scope::ChatSend)?;
    let p = &auth.0;
    let (owner, module_id, user_id) = match p.level {
        AccessLevel::Module => (MediaOwner::Module, p.module_id.clone(), None),
        AccessLevel::User if p.user_id.is_some() => (MediaOwner::User, None, p.user_id),
        // An admin login bound to a user (the owner in the web chat) sends
        // its files as that user, so they keep the user.
        l if l >= AccessLevel::Admin => (MediaOwner::Engine, None, p.user_id),
        _ => return Err(ApiError(Error::forbidden("this key cannot upload files"))),
    };
    let bytes = match read_upload(&s, &headers, body).await {
        Ok(b) => b,
        Err(max) => return Ok(too_large(max)),
    };
    let rec = s
        .engine
        .store_media(
            bytes,
            content_type(&headers).as_deref(),
            q.name.as_deref(),
            owner,
            module_id,
            user_id,
        )
        .await?;
    Ok(Json(rec.info()).into_response())
}

/// A name for `Content-Disposition`: ASCII letters, digits, `.`, `-`, `_`.
fn disposition_name(name: Option<&str>, id: &MediaId, mime: &str) -> String {
    let clean: String = name
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(80)
        .collect();
    if !clean.trim_matches('.').is_empty() {
        return clean;
    }
    let ext = mime.rsplit('/').next().unwrap_or("bin");
    let ext: String = ext.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!("{id}.{ext}")
}

/// Module keys and admins read any file; user keys only files they
/// uploaded or that were sent in their chats; others none.
pub async fn download(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<MediaId>,
) -> ApiResult<Response> {
    let p = &auth.0;
    let rec = s
        .engine
        .media(id)
        .await?
        .ok_or_else(|| Error::not_found(format!("media {id}")))?;
    let chat_scope = p.has(Scope::ChatSend) || p.has(Scope::ChatRead);
    let allowed = if p.is_admin() {
        true
    } else {
        match (p.level, p.user_id) {
            (AccessLevel::Module, _) => chat_scope,
            (AccessLevel::User, Some(user)) => {
                chat_scope && s.engine.user_can_read_media(id, user).await?
            }
            _ => false,
        }
    };
    if !allowed {
        return Err(ApiError(Error::forbidden("this key cannot read that file")));
    }
    let bytes = s.engine.media_bytes(&id).await?;
    // Rows stored before 0.8.1 may hold any type the client sent.
    let mime = if oshi_runtime::servable_mime(&rec.mime) {
        rec.mime.as_str()
    } else {
        "application/octet-stream"
    };
    let inline = mime != "application/octet-stream";
    let disposition = format!(
        "{}; filename=\"{}\"",
        if inline { "inline" } else { "attachment" },
        disposition_name(rec.name.as_deref(), &rec.id, mime)
    );
    let mut resp = bytes.into_response();
    let h = resp.headers_mut();
    let value = |v: &str| {
        HeaderValue::from_str(v)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"))
    };
    h.insert(header::CONTENT_TYPE, value(mime));
    h.insert(header::CONTENT_DISPOSITION, value(&disposition));
    crate::file_headers(h);
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    Ok(resp)
}

// ---- album ------------------------------------------------------------------

pub async fn album(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    to_json(s.engine.album().await?)
}

#[derive(Deserialize)]
pub struct AlbumQuery {
    description: Option<String>,
    /// Comma separated.
    tags: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
pub struct AlbumFromMedia {
    media_id: MediaId,
    description: String,
    #[serde(default)]
    tags: Vec<String>,
}

fn split_tags(tags: Option<&str>) -> Vec<String> {
    tags.unwrap_or_default()
        .split(',')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

/// A raw image body with `?description=`, or JSON `{media_id, description, tags}`.
pub async fn album_add(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<AlbumQuery>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    auth.require(Scope::CharacterWrite)?;
    let ctype = content_type(&headers);
    let bytes = match read_upload(&s, &headers, body).await {
        Ok(b) => b,
        Err(max) => return Ok(too_large(max)),
    };
    let entry = if ctype
        .as_deref()
        .is_some_and(|c| c.starts_with("application/json"))
    {
        let b: AlbumFromMedia = serde_json::from_slice(&bytes)
            .map_err(|e| Error::invalid(format!("album body: {e}")))?;
        s.engine
            .album_add(b.media_id, &b.description, b.tags)
            .await?
    } else {
        s.engine
            .album_upload(
                bytes,
                ctype.as_deref(),
                q.name.as_deref(),
                q.description.as_deref().unwrap_or_default(),
                split_tags(q.tags.as_deref()),
            )
            .await?
    };
    Ok(Json(serde_json::to_value(entry).map_err(Error::from)?).into_response())
}

#[derive(Deserialize)]
pub struct AlbumPatch {
    description: Option<String>,
    tags: Option<Vec<String>>,
}

pub async fn album_patch(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(b): Json<AlbumPatch>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    to_json(s.engine.album_update(id, b.description, b.tags).await?)
}

pub async fn album_remove(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    let removed = s.engine.album_remove(id).await?;
    if !removed {
        return Err(ApiError(Error::not_found(format!("album photo {id}"))));
    }
    to_json(json!({ "removed": true }))
}
