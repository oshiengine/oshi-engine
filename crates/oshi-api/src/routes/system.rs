use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use oshi_core::Error;
use oshi_core::config::EngineConfig;
use oshi_core::scope::Scope;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, ApiResult, ApiState, Auth};

pub async fn health(State(s): State<ApiState>) -> Json<Value> {
    Json(json!({ "status": "ok", "version": oshi_core::ENGINE_VERSION, "now": s.engine.now() }))
}

pub async fn status(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::StatusRead)?;
    Ok(Json(
        serde_json::to_value(s.engine.status().await?).map_err(Error::from)?,
    ))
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

/// Replaces the whole config and applies it live. Only a changed
/// `server.bind` needs a restart. Values set from env cannot change here;
/// attempts are listed in `locked_ignored`.
pub async fn put_settings(
    State(s): State<ApiState>,
    auth: Auth,
    Json(mut body): Json<Value>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::SettingsWrite)?;
    let current = serde_json::to_value(s.engine.config()).map_err(Error::from)?;
    unmask(&mut body, &current);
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
    let list = s.engine.incidents(q.limit.unwrap_or(50).min(200));
    Ok(Json(serde_json::to_value(list).map_err(Error::from)?))
}
