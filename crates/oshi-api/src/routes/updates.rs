//! Engine updates. Applying one downloads and verifies the release, takes
//! a backup (database snapshot, config, memory files, current binary),
//! swaps the binary and asks the launcher to restart. The launcher checks
//! the new version's health and restores the backup if it fails.
//!
//! Modules that have no release for the new core are listed first. A
//! manual update must confirm them; they are then held (disabled) until
//! a compatible release appears.

use axum::Json;
use axum::extract::State;
use oshi_core::Error;
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::scope::Scope;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiResult, ApiState, Auth};

pub async fn check(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::SystemUpdate)?;
    let latest = s.updater.check().await?;
    let report = match &latest {
        Some(rel) => Some(s.modules.check_core(&rel.version).await),
        None => None,
    };
    let blocked_by = report
        .as_ref()
        .map(|r| json!(r.left_behind()))
        .unwrap_or_else(|| json!([]));
    let modules = report
        .as_ref()
        .map(|r| json!(r.modules))
        .unwrap_or_else(|| json!([]));
    let module_auto = s.modules.config().auto_update;
    let auto_waits_for = report
        .as_ref()
        .map(|r| r.auto_waits_for(module_auto))
        .unwrap_or_default();
    Ok(Json(json!({
        "current": oshi_core::ENGINE_VERSION,
        "latest": latest,
        "auto": s.updater.config().auto,
        "blocked_by": blocked_by,
        "auto_waits_for": auto_waits_for,
        "modules": modules,
    })))
}

#[derive(Deserialize)]
pub struct ApplyBody {
    /// Install even though some modules have no release for the new core.
    /// They are disabled until one appears.
    #[serde(default)]
    confirm_left_behind: bool,
}

pub async fn apply(
    State(s): State<ApiState>,
    auth: Auth,
    body: Option<Json<ApplyBody>>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::SystemUpdate)?;
    let confirm = body.is_some_and(|b| b.confirm_left_behind);
    let rel = s
        .updater
        .check()
        .await?
        .ok_or_else(|| Error::conflict("already on the latest version"))?;
    let report = s.modules.check_core(&rel.version).await;
    let hold = report.left_behind_ids();
    if !hold.is_empty() && !confirm {
        return Err(Error::conflict(format!(
            "{} has no compatible release yet for: {}. Send {{\"confirm_left_behind\": true}} \
             to update anyway; they stay disabled until they have one",
            rel.version,
            hold.join(", ")
        ))
        .into());
    }
    let version = rel.version.to_string();
    let state = s.clone();
    let held = hold.clone();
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
        match apply_inner(&state, &rel, &held).await {
            Ok(()) => {
                publish("restarting", Some(rel.version.to_string()));
                state.restart.notify_one();
            }
            Err(e) => publish("failed", Some(e.to_string())),
        }
    });
    Ok(Json(
        json!({ "status": "applying", "version": version, "held": hold }),
    ))
}

/// Downloads, verifies, backs up and swaps in a release. Modules in
/// `hold` are disabled until they have a release for it; that happens
/// after the backup, so a rollback brings them back as they were. The
/// caller then asks the launcher to restart (see `ApiState::restart`).
pub async fn apply_inner(
    s: &ApiState,
    rel: &oshi_update::ReleaseInfo,
    hold: &[String],
) -> oshi_core::Result<()> {
    let staged = s.updater.download(rel).await?;
    let snapshot = s.engine.paths().run_dir().join("pre-update.db");
    s.engine.db().backup_to(&snapshot).await?;
    let exe = std::env::current_exe()?;
    let backup = s.updater.backup("pre-update", &exe, Some(&snapshot))?;
    let _ = std::fs::remove_file(&snapshot);
    if let Err(e) = s.modules.hold(hold, &rel.version).await {
        let _ = s.modules.unhold(hold, &rel.version).await;
        return Err(e);
    }
    if let Err(e) = s.updater.swap_binary(&staged) {
        let _ = s.modules.unhold(hold, &rel.version).await;
        return Err(e);
    }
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
