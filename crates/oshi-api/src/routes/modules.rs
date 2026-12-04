use axum::Json;
use axum::extract::{Path, Query, State};
use oshi_core::Error;
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::module::{ModuleHealth, ModuleHello};
use oshi_core::presence::PresenceReport;
use oshi_core::scope::{AccessLevel, Scope};
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::{ApiError, ApiResult, ApiState, Auth};

/// A module announces its platforms and tools.
pub async fn hello(
    State(s): State<ApiState>,
    auth: Auth,
    Json(h): Json<ModuleHello>,
) -> ApiResult<Json<Value>> {
    let p = &auth.0;
    let allowed = p.is_admin()
        || (p.level == AccessLevel::Module && p.module_id.as_deref() == Some(h.module_id.as_str()));
    if !allowed {
        return Err(ApiError(Error::forbidden(
            "a module may only register itself",
        )));
    }
    if !h.tools.is_empty() {
        auth.require(Scope::ToolsProvide)?;
    }
    s.engine.register_module(h);
    to_json(json!({ "engine_version": oshi_core::ENGINE_VERSION }))
}

/// The module id of a real module key.
fn own_module(auth: &Auth) -> Result<String, Error> {
    auth.0
        .module_id
        .clone()
        .filter(|_| auth.0.level == AccessLevel::Module)
        .ok_or_else(|| Error::forbidden("not a module key"))
}

/// Settings of the calling module, secrets included.
pub async fn self_settings(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    let id = own_module(&auth)?;
    to_json(s.modules.settings(&id, false)?)
}

/// `POST /v1/modules/self/health`: the calling module says whether the
/// service behind it works.
pub async fn self_health(
    State(s): State<ApiState>,
    auth: Auth,
    Json(h): Json<ModuleHealth>,
) -> ApiResult<Json<Value>> {
    let id = own_module(&auth)?;
    to_json(json!({ "failing": s.engine.set_module_health(&id, h) }))
}

/// `POST /v1/modules/self/presence`: the calling module says whether an
/// account on its platform is online, idle or offline.
pub async fn self_presence(
    State(s): State<ApiState>,
    auth: Auth,
    Json(r): Json<PresenceReport>,
) -> ApiResult<Json<Value>> {
    let id = own_module(&auth)?;
    let user = s.engine.report_presence(&id, r).await?;
    to_json(json!({ "user_id": user }))
}

pub async fn list(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::ModulesRead)?;
    let connected: Vec<String> = s
        .engine
        .modules()
        .into_iter()
        .map(|m| m.hello.module_id)
        .collect();
    let problems = s.engine.module_problems();
    let out: Vec<Value> = s
        .modules
        .list_with_store()
        .await
        .into_iter()
        .map(|mut m| {
            let id = m.installed.id.clone();
            let failing = problems.iter().find(|p| p.module_id == id);
            if failing.is_some() && m.running {
                m.status = "failing".into();
            }
            json!({ "module": m, "connected": connected.contains(&id), "failing": failing })
        })
        .collect();
    to_json(json!({ "installed": out, "connected": connected, "failing": problems }))
}

#[derive(Deserialize)]
pub struct StoreQuery {
    q: Option<String>,
}

pub async fn store(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<StoreQuery>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ModulesRead)?;
    to_json(s.modules.store(q.q.as_deref()).await?)
}

#[derive(Deserialize)]
pub struct InstallBody {
    id: Option<String>,
    version: Option<semver::Version>,
    /// Install from a local directory containing `oshi-module.toml`.
    path: Option<std::path::PathBuf>,
    /// With `path`: run in place instead of copying (development).
    #[serde(default)]
    link: bool,
}

pub async fn install(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<InstallBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ModulesManage)?;
    if b.path.is_some() && auth.0.level < AccessLevel::Owner {
        return Err(ApiError(Error::forbidden(
            "only the owner can install from a path on the server",
        )));
    }
    let installed = match (b.path, b.id) {
        (Some(p), _) => s.modules.install_path(&p, b.link).await?,
        (None, Some(id)) => s.modules.install(&id, b.version).await?,
        (None, None) => return Err(ApiError(Error::invalid("give `id` or `path`"))),
    };
    to_json(installed)
}

pub async fn remove(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ModulesManage)?;
    s.modules.remove(&id).await?;
    s.engine.unregister_module(&id);
    to_json(json!({ "removed": true }))
}

pub async fn enable(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ModulesManage)?;
    s.modules.enable(&id).await?;
    to_json(json!({ "enabled": true }))
}

pub async fn disable(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ModulesManage)?;
    s.modules.disable(&id).await?;
    s.engine.unregister_module(&id);
    to_json(json!({ "enabled": false }))
}

pub async fn update(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ModulesManage)?;
    let was_held = s.modules.installed(&id)?.is_some_and(|m| m.held.is_some());
    let v = s.modules.update(&id).await?;
    let now = s.modules.installed(&id)?;
    let resumed = was_held && now.as_ref().is_some_and(|m| m.held.is_none() && m.enabled);
    to_json(json!({
        "updated_to": v,
        "resumed": resumed,
        "held": now.and_then(|m| m.held),
    }))
}

pub async fn rollback(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ModulesManage)?;
    let v = s.modules.rollback(&id).await?;
    to_json(json!({ "version": v }))
}

pub async fn get_settings(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ModulesRead)?;
    to_json(s.modules.settings(&id, true)?)
}

/// `GET /v1/modules/{id}/schema`: the settings form of a module, from its
/// manifest, and its UI part.
pub async fn schema(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ModulesRead)?;
    let m = s.modules.get(&id)?.manifest;
    let locked = s.modules.locked(&id)?;
    to_json(json!({ "module": id, "schema": m.settings, "ui": m.ui, "locked": locked }))
}

pub async fn put_settings(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
    Json(patch): Json<Value>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ModulesManage)?;
    let v = s.modules.set_settings(&id, patch).await?;
    crate::sync_module_secrets(&s.engine, &s.modules);
    s.engine.events().publish(
        Audience::Module(id.clone()),
        EngineEvent::ModuleSettingsChanged { module_id: id },
    );
    to_json(v)
}
