//! The message log (admins) and debug mode (owner).

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, Utc};
use oshi_core::Error;
use oshi_core::ids::{ChatId, MessageId, UserId};
use oshi_core::platform::Platform;
use oshi_core::scope::{AccessLevel, Scope};
use oshi_store::DebugQuery;
use oshi_store::chats::{self, Direction, LogQuery};
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::auth::Auth;
use crate::error::ApiError;
use crate::{ApiResult, ApiState};

/// The message log is every chat at once: admins whose key may read chats.
fn admin(auth: &Auth) -> Result<(), ApiError> {
    if !auth.0.is_admin() {
        return Err(ApiError(Error::forbidden("admins only")));
    }
    auth.require(Scope::ChatRead)
}

/// Debug entries hold everyone's messages, prompts and notes: owner only,
/// with `scope` on the key as well.
fn owner(auth: &Auth, scope: Scope) -> Result<(), ApiError> {
    if auth.0.level < AccessLevel::Owner {
        return Err(ApiError(Error::forbidden(
            "only the owner can read or change debug mode",
        )));
    }
    auth.require(scope)
}

/// An id filter: empty means none, anything else must parse.
fn id<T: std::str::FromStr>(v: &Option<String>, what: &str) -> Result<Option<T>, ApiError> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => s
            .parse()
            .map(Some)
            .map_err(|_| ApiError(Error::invalid(format!("`{s}` is not a {what} id")))),
    }
}

#[derive(Deserialize, Default)]
pub struct MessageLogQuery {
    user: Option<String>,
    platform: Option<String>,
    chat: Option<String>,
    /// `in`, `out` or `engine`.
    direction: Option<String>,
    /// Leave out notes and notices the engine made.
    hide_engine: Option<bool>,
    q: Option<String>,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    before: Option<String>,
    after: Option<String>,
    limit: Option<usize>,
}

/// `GET /v1/logs/messages`: every message on every platform, newest
/// first. Admins and the owner.
pub async fn messages(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<MessageLogQuery>,
) -> ApiResult<Json<Value>> {
    admin(&auth)?;
    let direction = match q
        .direction
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        None => None,
        Some(d) => Some(
            Direction::parse(d)
                .ok_or_else(|| ApiError(Error::invalid("direction is `in`, `out` or `engine`")))?,
        ),
    };
    let limit = q.limit.unwrap_or(100).clamp(1, chats::LOG_PAGE);
    let query = LogQuery {
        user: id::<UserId>(&q.user, "user")?,
        platform: q
            .platform
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(Platform::new),
        chat: id::<ChatId>(&q.chat, "chat")?,
        direction,
        hide_engine: q.hide_engine.unwrap_or(false),
        q: q.q.clone(),
        from: q.from,
        to: q.to,
        before: id::<MessageId>(&q.before, "message")?,
        after: id::<MessageId>(&q.after, "message")?,
        // One more tells whether there are older ones.
        limit: limit + 1,
    };
    let forward = query.after.is_some() && query.before.is_none();
    let mut rows = s.engine.db().call(move |c| chats::log(c, &query)).await?;
    let more = rows.len() > limit;
    if more {
        if forward {
            rows.remove(0);
        } else {
            rows.truncate(limit);
        }
    }
    Ok(Json(json!({ "messages": rows, "more": more })))
}

/// `GET /v1/debug`: whether debug mode is on and how much it keeps.
pub async fn status(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    owner(&auth, Scope::SettingsRead)?;
    to_json(s.engine.debug_status().await?)
}

#[derive(Deserialize)]
pub struct Switch {
    enabled: bool,
}

/// `PUT /v1/debug {"enabled"}`: turns debug mode on or off, saved in the
/// settings like `logging.debug`.
pub async fn switch(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<Switch>,
) -> ApiResult<Json<Value>> {
    owner(&auth, Scope::SettingsWrite)?;
    let locked = s.engine.locked_settings();
    if locked.contains_key("logging.debug") || locked.contains_key("logging") {
        return Err(ApiError(Error::conflict(
            "debug mode is set in the env file; change OSHI_LOGGING__DEBUG there",
        )));
    }
    s.engine.set_debug(b.enabled).await?;
    to_json(s.engine.debug_status().await?)
}

#[derive(Deserialize, Default)]
pub struct EntryQuery {
    /// Comma separated groups (`llm`) or kinds (`llm.request`).
    kind: Option<String>,
    user: Option<String>,
    chat: Option<String>,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    q: Option<String>,
    before: Option<i64>,
    after: Option<i64>,
    limit: Option<usize>,
}

/// `GET /v1/debug/entries`: entries newest first without bodies, the
/// count per group for the same filters, and whether there are older ones.
pub async fn entries(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<EntryQuery>,
) -> ApiResult<Json<Value>> {
    owner(&auth, Scope::ChatRead)?;
    let limit = q
        .limit
        .unwrap_or(100)
        .clamp(1, oshi_store::debug_log::DEBUG_PAGE);
    let query = DebugQuery {
        kinds: q
            .kind
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .collect(),
        user: id::<UserId>(&q.user, "user")?,
        chat: id::<ChatId>(&q.chat, "chat")?,
        from: q.from,
        to: q.to,
        q: q.q.clone(),
        before: q.before,
        after: q.after,
        limit: limit + 1,
    };
    let forward = query.after.is_some() && query.before.is_none();
    let (mut rows, groups) = s.engine.debug_entries(query).await?;
    let more = rows.len() > limit;
    if more {
        if forward {
            rows.remove(0);
        } else {
            rows.truncate(limit);
        }
    }
    let counts: serde_json::Map<String, Value> =
        groups.into_iter().map(|(g, n)| (g, json!(n))).collect();
    Ok(Json(json!({
        "entries": rows,
        "counts": counts,
        "more": more,
        "enabled": s.engine.debug_log().is_on(),
        "dropped": s.engine.debug_log().dropped(),
    })))
}

/// `GET /v1/debug/entries/{id}`: one entry with its body.
pub async fn entry(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    owner(&auth, Scope::ChatRead)?;
    let e = s
        .engine
        .debug_entry(id)
        .await?
        .ok_or_else(|| Error::not_found("debug entry"))?;
    to_json(e)
}

/// `DELETE /v1/debug/entries`: the whole debug log, table and files.
pub async fn clear(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    owner(&auth, Scope::SettingsWrite)?;
    let n = s.engine.debug_clear().await?;
    Ok(Json(json!({ "removed": n })))
}
