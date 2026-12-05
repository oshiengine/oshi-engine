use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use oshi_core::Error;
use oshi_core::config::EngineConfig;
use oshi_core::config_schema::{FieldType, settings_schema};
use oshi_core::scope::{AccessLevel, Scope};
use oshi_runtime::scheduler::{Job, JobKind};
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::{ApiError, ApiResult, ApiState, Auth};

pub async fn health(State(s): State<ApiState>) -> Json<Value> {
    Json(json!({ "status": "ok", "version": oshi_core::ENGINE_VERSION, "now": s.engine.now() }))
}

pub async fn status(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::StatusRead)?;
    auth.require_not_user()?;
    to_json(s.engine.status().await?)
}

/// Server clock, for clients that sync animations.
pub async fn time(State(s): State<ApiState>, _auth: Auth) -> Json<Value> {
    let now = s.engine.now();
    Json(json!({ "now": now, "unix_ms": now.timestamp_millis() }))
}

/// Fluent source for a locale. Public, the UI needs it before login.
pub async fn i18n(Path(locale): Path<String>) -> ApiResult<impl IntoResponse> {
    let src = oshi_i18n::global()
        .source(&locale)
        .ok_or_else(|| Error::not_found(format!("locale {locale}")))?;
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], src))
}

fn mask_secrets(v: &mut Value) {
    match v {
        Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                let secret = k == "api_key" || k.ends_with("token") || k.ends_with("password");
                if secret && val.is_string() && !val.as_str().unwrap_or_default().is_empty() {
                    *val = Value::String("••••".into());
                } else if k == "headers"
                    && let Value::Object(headers) = val
                {
                    // Extra provider headers often carry a key.
                    for h in headers.values_mut() {
                        if h.as_str().is_some_and(|s| !s.is_empty()) {
                            *h = Value::String("••••".into());
                        }
                    }
                } else {
                    mask_secrets(val);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_secrets),
        _ => {}
    }
}

/// Copies masked secrets back from the current config, so a UI that only
/// saw `••••` does not erase them.
fn unmask(new: &mut Value, old: &Value) {
    if let (Value::Object(n), Value::Object(o)) = (new, old) {
        for (k, v) in n.iter_mut() {
            match (v.as_str(), o.get(k)) {
                (Some("••••"), Some(prev)) => *v = prev.clone(),
                (_, Some(prev)) => unmask(v, prev),
                _ => {}
            }
        }
    }
}

pub async fn get_settings(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::SettingsRead)?;
    let mut v = serde_json::to_value(s.engine.config()).map_err(Error::from)?;
    mask_secrets(&mut v);
    Ok(Json(v))
}

/// Settings that decide which code runs on the server (engine updates,
/// the module store, avatar runtimes) and debug mode, which records
/// everyone's messages and prompts; admins cannot change them.
const OWNER_SETTINGS: [&str; 4] = [
    "/updates",
    "/modules/registry_url",
    "/avatar/core_url",
    "/logging/debug",
];

/// Replaces the whole config and applies it live. Only a changed
/// `server.bind` needs a restart. Values set from env cannot change here;
/// attempts are listed in `locked_ignored`.
pub async fn put_settings(
    State(s): State<ApiState>,
    auth: Auth,
    Json(mut body): Json<Value>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::SettingsWrite)?;
    // `live2d` is the old name of `avatar`.
    oshi_core::config::migrate_legacy_json(&mut body);
    let current = serde_json::to_value(s.engine.config()).map_err(Error::from)?;
    unmask(&mut body, &current);
    if auth.0.level < AccessLevel::Owner
        && let Some(path) = OWNER_SETTINGS
            .iter()
            .find(|p| body.pointer(p) != current.pointer(p))
    {
        return Err(ApiError(Error::forbidden(format!(
            "only the owner can change {}",
            path.trim_start_matches('/').replace('/', ".")
        ))));
    }
    let cfg: EngineConfig =
        serde_json::from_value(body).map_err(|e| Error::invalid(format!("settings: {e}")))?;
    let applied = s.engine.apply_config(cfg).await?;
    Ok(Json(json!({
        "saved": true,
        "restart_required": applied.restart_required,
        "locked_ignored": applied.locked_ignored,
    })))
}

/// Settings set from env, with the variable each comes from.
pub async fn locked_settings(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::SettingsRead)?;
    Ok(Json(json!({ "locked": s.engine.locked_settings() })))
}

pub async fn model_profiles(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::SettingsRead)?;
    let llm = s.engine.llm();
    Ok(Json(json!({
        "chat": { "provider": llm.chat.provider_name, "model": llm.chat.model, "profile": llm.chat.profile },
        "background": { "provider": llm.background.provider_name, "model": llm.background.model, "profile": llm.background.profile.id },
        "embedding": llm.embedding.as_ref().map(|e| json!({ "model": e.model, "dimensions": e.dimensions })),
    })))
}

pub async fn model_check(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::SettingsRead)?;
    let results = s.engine.llm().check().await;
    let out: Vec<Value> = results
        .into_iter()
        .map(|(name, r)| match r {
            Ok(()) => json!({ "provider": name, "ok": true }),
            Err(e) => json!({ "provider": name, "ok": false, "error": e.to_string() }),
        })
        .collect();
    Ok(Json(json!({ "providers": out })))
}

#[derive(Deserialize)]
pub struct LimitQuery {
    limit: Option<usize>,
}

pub async fn incidents(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<LimitQuery>,
) -> ApiResult<Json<Value>> {
    if !auth.0.is_admin() {
        return Err(ApiError(Error::forbidden("admin only")));
    }
    // Incidents quote what she wrote in chats.
    auth.require(Scope::ChatRead)?;
    let list = s.engine.incidents(q.limit.unwrap_or(50).min(200));
    to_json(list)
}

/// `GET /v1/settings/schema`: a type hint for every settings path, with
/// its default where it has one.
pub async fn settings_schema_route(auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::SettingsRead)?;
    let defaults = serde_json::to_value(EngineConfig::default()).map_err(Error::from)?;
    let locales = oshi_i18n::global().locales();
    let mut fields = serde_json::Map::new();
    for (path, mut field) in settings_schema() {
        if path == "locale.default" {
            field.kind = FieldType::Enum;
            field.options = Some(locales.clone());
        }
        let mut v = serde_json::to_value(&field).map_err(Error::from)?;
        if !path.contains('*')
            && !matches!(field.kind, FieldType::Section | FieldType::Map)
            && let Some(d) = path
                .split('.')
                .try_fold(&defaults, |cur, k| cur.get(k))
                .filter(|d| !d.is_null())
        {
            v["default"] = d.clone();
        }
        fields.insert(path, v);
    }
    Ok(Json(json!({ "fields": fields })))
}

fn job_kind(k: &JobKind) -> (&'static str, Option<&'static str>) {
    match k {
        JobKind::Reply => ("reply", None),
        JobKind::Initiative { reason, .. } => ("initiative", Some(reason.as_str())),
        JobKind::Goodbye { .. } => ("goodbye", None),
        JobKind::CheckBack { .. } => ("check_back", None),
    }
}

/// `GET /v1/queue`: the replies, check-backs, spontaneous messages and
/// goodbyes waiting, and the one running now.
pub async fn queue(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::StatusRead)?;
    auth.require_not_user()?;
    let now = s.engine.now();
    let running = s.engine.running_job();
    let mut pending = s.engine.pending_jobs();
    pending.sort_by_key(|j| j.not_before);
    let jobs: Vec<Job> = running.iter().chain(pending.iter()).cloned().collect();
    let resolved = s
        .engine
        .db()
        .call(move |c| {
            let mut out = Vec::new();
            for j in &jobs {
                let chat = match j.chat_id {
                    Some(id) => oshi_store::chats::get(c, &id)?,
                    None => None,
                };
                let uid = match &j.kind {
                    JobKind::Initiative { user_id, .. } => Some(*user_id),
                    _ => chat.as_ref().and_then(|c| c.user_id),
                };
                let user = match uid {
                    Some(id) => oshi_store::users::get(c, &id)?,
                    None => None,
                };
                out.push((chat, uid, user.map(|u| u.display_name)));
            }
            Ok(out)
        })
        .await?;
    let mut rows =
        running
            .iter()
            .chain(pending.iter())
            .zip(resolved)
            .map(|(j, (chat, uid, name))| {
                let (kind, reason) = job_kind(&j.kind);
                let platform = j
                    .platform
                    .clone()
                    .or_else(|| chat.as_ref().map(|c| c.platform.clone()));
                let online = platform.as_ref().is_some_and(|p| s.engine.online_on(p));
                json!({
                    "kind": kind,
                    "reason": reason,
                    "chat_id": j.chat_id,
                    "chat_title": chat.as_ref().and_then(|c| c.title.clone()),
                    "platform": platform,
                    "user_id": uid,
                    "user_name": name,
                    "priority": j.priority,
                    "created_at": j.created_at,
                    "not_before": j.not_before,
                    "waiting_for_presence": j.on_presence && j.not_before > now && !online,
                    "ready": j.not_before <= now || (j.on_presence && online),
                })
            });
    let running_row = if running.is_some() { rows.next() } else { None };
    let pending_rows: Vec<Value> = rows.collect();
    Ok(Json(json!({
        "now": now,
        "busy": running_row.is_some(),
        "running": running_row,
        "pending": pending_rows,
    })))
}
