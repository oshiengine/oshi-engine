//! Calendars a person connects, and links to her schedule.
//!
//! A person manages their own (a key bound to them); admins manage anyone's
//! with users:write. Only admins may add a source on a private address.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::Duration;
use oshi_core::Error;
use oshi_core::feature;
use oshi_core::ids::UserId;
use oshi_core::scope::{AccessLevel, Scope};
use oshi_runtime::calendar::{NewSource, SourcePatch};
use oshi_store::calendar::CalendarSource;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, ApiResult, ApiState, Auth};

fn to_json<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(serde_json::to_value(v).map_err(Error::from)?))
}

#[derive(Deserialize)]
pub struct UserQuery {
    user: Option<UserId>,
}

/// The user a request acts for: a bound key acts for itself, an admin may
/// name anyone. Returns whether the caller is an admin.
fn target(auth: &Auth, user: Option<UserId>, write: bool) -> ApiResult<(UserId, bool)> {
    let admin = auth.0.has(if write {
        Scope::UsersWrite
    } else {
        Scope::UsersRead
    }) && matches!(auth.0.level, AccessLevel::Admin | AccessLevel::Owner);
    match (user, auth.0.user_id) {
        (Some(u), _) if admin => Ok((u, true)),
        (Some(u), Some(me)) if u == me => Ok((u, false)),
        (None, Some(me)) => Ok((me, admin)),
        _ => Err(ApiError(Error::forbidden("only for your own calendars"))),
    }
}

async fn own_source(s: &ApiState, auth: &Auth, id: &str, write: bool) -> ApiResult<CalendarSource> {
    let src = s.engine.calendar_source(id).await?;
    target(auth, Some(src.user_id), write)?;
    Ok(src)
}

/// A person can connect calendars only with the `calendar` feature on.
async fn require_feature(s: &ApiState, user: UserId, admin: bool) -> ApiResult<()> {
    if admin {
        return Ok(());
    }
    let u = s
        .engine
        .db()
        .call(move |c| oshi_store::users::get(c, &user))
        .await?
        .ok_or_else(|| Error::not_found("user"))?;
    if !s.engine.feature_enabled(&u, feature::CALENDAR) {
        return Err(ApiError(Error::forbidden(
            "calendars are not turned on for you",
        )));
    }
    Ok(())
}

/// `GET /v1/calendars?user=`: sources, without passwords.
pub async fn list(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<UserQuery>,
) -> ApiResult<Json<Value>> {
    let all = q.user.is_none()
        && auth.0.has(Scope::UsersRead)
        && matches!(auth.0.level, AccessLevel::Admin | AccessLevel::Owner);
    let user = if all {
        None
    } else {
        Some(target(&auth, q.user, false)?.0)
    };
    to_json(s.engine.calendar_sources(user).await?)
}

#[derive(Deserialize)]
pub struct AddBody {
    #[serde(flatten)]
    source: NewSource,
    user: Option<UserId>,
    /// Admins only: the server is on a private address (a home Nextcloud).
    #[serde(default)]
    allow_private: bool,
}

/// `POST /v1/calendars`: connects a calendar and reads it once.
pub async fn add(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<AddBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    auth.require(Scope::ChatSend)
        .or_else(|_| auth.require(Scope::UsersWrite))?;
    let (user, admin) = target(&auth, b.user, true)?;
    if b.allow_private && !admin {
        return Err(ApiError(Error::forbidden(
            "only admins can add calendars on private addresses",
        )));
    }
    require_feature(&s, user, admin).await?;
    let src = s
        .engine
        .add_calendar(user, b.source, b.allow_private)
        .await?;
    Ok((StatusCode::CREATED, to_json(src)?))
}

pub async fn get(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    to_json(own_source(&s, &auth, &id, false).await?)
}

pub async fn patch(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
    Json(p): Json<SourcePatch>,
) -> ApiResult<Json<Value>> {
    own_source(&s, &auth, &id, true).await?;
    to_json(s.engine.update_calendar(&id, p).await?)
}

pub async fn remove(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    own_source(&s, &auth, &id, true).await?;
    to_json(json!({ "deleted": s.engine.remove_calendar(&id).await? }))
}

/// `POST /v1/calendars/{id}/sync`: reads it now.
pub async fn sync(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    own_source(&s, &auth, &id, true).await?;
    let events = s.engine.sync_calendar(&id).await?;
    to_json(json!({ "events": events, "source": s.engine.calendar_source(&id).await? }))
}

#[derive(Deserialize)]
pub struct EventsQuery {
    user: Option<UserId>,
    days: Option<u32>,
}

/// `GET /v1/calendars/events?user=&days=`: what she knows of the person's
/// plans, from yesterday to `days` ahead.
pub async fn events(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<EventsQuery>,
) -> ApiResult<Json<Value>> {
    let (user, _) = target(&auth, q.user, false)?;
    let now = s.engine.now();
    let from = now - Duration::days(1);
    let to = now + Duration::days(q.days.unwrap_or(7).clamp(1, 60) as i64);
    let list = s
        .engine
        .db()
        .call(move |c| oshi_store::calendar::events_between(c, &user, from, to))
        .await?;
    to_json(list)
}

/// `GET /v1/calendar/feeds?user=`.
pub async fn feeds(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<UserQuery>,
) -> ApiResult<Json<Value>> {
    let (user, _) = target(&auth, q.user, false)?;
    to_json(s.engine.feeds(Some(user)).await?)
}

#[derive(Deserialize, Default)]
pub struct FeedBody {
    user: Option<UserId>,
}

/// `POST /v1/calendar/feeds`: a link to her schedule, shown once.
pub async fn create_feed(
    State(s): State<ApiState>,
    auth: Auth,
    body: Option<Json<FeedBody>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let (user, admin) = target(&auth, b.user, true)?;
    require_feature(&s, user, admin).await?;
    if s.engine.config().calendar.her_feed == oshi_core::config::HerFeed::Off {
        return Err(ApiError(Error::forbidden("her calendar is not shared")));
    }
    let (feed, token) = s.engine.create_feed(user).await?;
    let path = format!("/v1/calendar/her/{token}.ics");
    let base = s.engine.server_config().public_base().map(str::to_string);
    let mut v = serde_json::to_value(&feed).map_err(Error::from)?;
    v["path"] = json!(path);
    v["url"] = json!(base.as_ref().map(|b| format!("{b}{path}")));
    v["webcal"] = json!(base.as_ref().and_then(|b| {
        b.strip_prefix("https://")
            .or_else(|| b.strip_prefix("http://"))
            .map(|h| format!("webcal://{h}{path}"))
    }));
    Ok((StatusCode::CREATED, Json(v)))
}

pub async fn delete_feed(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let feed = s
        .engine
        .feed(&id)
        .await?
        .ok_or_else(|| Error::not_found("feed"))?;
    target(&auth, Some(feed.user_id), true)?;
    to_json(json!({ "deleted": s.engine.delete_feed(&id).await? }))
}

/// `GET /v1/calendar/her/{token}.ics`: her schedule for calendar apps.
/// The token is the only key; a wrong one is a plain 404.
pub async fn her_ics(State(s): State<ApiState>, Path(file): Path<String>) -> Response {
    let token = file.strip_suffix(".ics").unwrap_or(&file);
    match s.engine.feed_ics(token).await {
        Ok(Some(text)) => {
            let mut r = text.into_response();
            let h = r.headers_mut();
            h.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/calendar; charset=utf-8"),
            );
            h.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=900"),
            );
            h.insert(
                "x-content-type-options",
                HeaderValue::from_static("nosniff"),
            );
            r
        }
        Ok(None) => (StatusCode::NOT_FOUND, "not found").into_response(),
        Err(e) => ApiError(e).into_response(),
    }
}
