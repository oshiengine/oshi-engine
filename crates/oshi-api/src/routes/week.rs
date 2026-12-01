//! Her week: blocks, presets and previews (`life.md`, Her week).

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::NaiveDate;
use oshi_core::Error;
use oshi_core::scope::Scope;
use oshi_core::week::{self, WeekBlock};
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::{ApiResult, ApiState, Auth};

fn read(auth: &Auth) -> Result<(), crate::ApiError> {
    auth.require(Scope::CharacterRead)?;
    // People see her day through the calendar feed.
    auth.require_not_user()?;
    Ok(())
}

pub async fn get_week(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    read(&auth)?;
    to_json(s.engine.week())
}

#[derive(Deserialize)]
pub struct WeekBody {
    blocks: Vec<WeekBlock>,
}

/// Replaces the whole week.
pub async fn put_week(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<WeekBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    to_json(s.engine.save_week(b.blocks).await?)
}

/// Forgets the saved week; her occupation drives her days again.
pub async fn reset_week(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    to_json(s.engine.reset_week().await?)
}

#[derive(Deserialize)]
pub struct AddBody {
    block: Option<WeekBlock>,
    preset: Option<String>,
}

/// Adds one block, or every block of a preset.
pub async fn add_block(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<AddBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    let blocks = match (b.block, b.preset) {
        (Some(block), None) => vec![block],
        (None, Some(id)) => {
            let today = s.engine.week_preview(None, None, 1)?.today;
            week::preset(id.trim(), today)
                .ok_or_else(|| Error::invalid(format!("no preset `{id}`")))?
                .blocks
        }
        _ => {
            return Err(crate::ApiError(Error::invalid(
                "send either `block` or `preset`",
            )));
        }
    };
    to_json(s.engine.add_week_blocks(blocks).await?)
}

pub async fn put_block(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
    Json(block): Json<WeekBlock>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    to_json(s.engine.update_week_block(&id, block).await?)
}

pub async fn delete_block(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    to_json(s.engine.remove_week_block(&id).await?)
}

/// Presets with their names in the default locale.
pub async fn presets(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    read(&auth)?;
    let list: Vec<Value> = s
        .engine
        .week_presets()
        .into_iter()
        .map(|p| {
            let key = format!("engine-preset-{}", p.id.replace('_', "-"));
            json!({ "id": p.id, "name": oshi_i18n::t(&key), "blocks": p.blocks })
        })
        .collect();
    to_json(json!({ "presets": list }))
}

#[derive(Deserialize)]
pub struct PreviewQuery {
    date: Option<NaiveDate>,
    days: Option<u32>,
}

/// Plans for a stretch of days (7 by default) with the source of every
/// block and what became of each block of the week.
pub async fn preview(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<PreviewQuery>,
) -> ApiResult<Json<Value>> {
    read(&auth)?;
    to_json(s.engine.week_preview(None, q.date, q.days.unwrap_or(7))?)
}

#[derive(Deserialize)]
pub struct DraftBody {
    blocks: Vec<WeekBlock>,
    date: Option<NaiveDate>,
    days: Option<u32>,
}

/// The same for a week that is not saved, as the form edits it.
pub async fn preview_draft(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<DraftBody>,
) -> ApiResult<Json<Value>> {
    read(&auth)?;
    to_json(
        s.engine
            .week_preview(Some(b.blocks), b.date, b.days.unwrap_or(7))?,
    )
}
