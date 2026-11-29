//! Engine updates. Applying one downloads and verifies the release, takes
//! a backup (database snapshot, config, memory files, current binary),
//! swaps the binary and asks the launcher to restart. The launcher checks
//! the new version's health and restores the backup if it fails.

use axum::Json;
use axum::extract::State;
use oshi_core::Error;
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::scope::Scope;
use serde_json::{Value, json};

use crate::{ApiResult, ApiState, Auth};

pub async fn check(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::SystemUpdate)?;
    let latest = s.updater.check().await?;
    Ok(Json(
        json!({ "current": oshi_core::ENGINE_VERSION, "latest": latest }),
    ))
}

pub async fn apply(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::SystemUpdate)?;
    let rel = s
        .updater
        .check()
        .await?
        .ok_or_else(|| Error::conflict("already on the latest version"))?;
    let version = rel.version.to_string();
    let state = s.clone();
    tokio::spawn(async move {
        let publish = |status: &str, detail: Option<String>| {
            state.engine.events().publish(
                Audience::Admin,
                EngineEvent::UpdateStatus {
                    component: "engine".into(),
                    status: status.into(),
                    detail,
                },
            )
        };
        publish("downloading", Some(rel.version.to_string()));
        match apply_inner(&state, &rel).await {
            Ok(()) => {
                publish("restarting", Some(rel.version.to_string()));
                state.restart.notify_one();
            }
            Err(e) => publish("failed", Some(e.to_string())),
        }
    });
    Ok(Json(json!({ "status": "applying", "version": version })))
}

/// Downloads, verifies, backs up and swaps in a release. The caller then
/// asks the launcher to restart (see `ApiState::restart`).
pub async fn apply_inner(s: &ApiState, rel: &oshi_update::ReleaseInfo) -> oshi_core::Result<()> {
    let staged = s.updater.download(rel).await?;
    let snapshot = s.engine.paths().run_dir().join("pre-update.db");
    s.engine.db().backup_to(&snapshot).await?;
    let exe = std::env::current_exe()?;
    let backup = s.updater.backup("pre-update", &exe, Some(&snapshot))?;
    let _ = std::fs::remove_file(&snapshot);
    s.updater.swap_binary(&staged)?;
    s.updater.write_marker(&oshi_update::UpdateMarker::pending(
        oshi_core::ENGINE_VERSION
            .parse()
            .map_err(|e| Error::internal(format!("{e}")))?,
        rel.version.clone(),
        backup.path.clone(),
        s.engine.now(),
    ))?;
    Ok(())
}

pub async fn backups(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::SystemUpdate)?;
    Ok(Json(
        serde_json::to_value(s.updater.list_backups()?).map_err(Error::from)?,
    ))
}
