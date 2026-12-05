//! Places and travel times.

use axum::Json;
use axum::extract::{Path, Query, State};
use oshi_core::Error;
use oshi_core::character::TravelMeans;
use oshi_core::scope::Scope;
use oshi_runtime::contacts::Asker;
use oshi_runtime::travel::{PlaceInput, TripRequest};
use oshi_travel::{Mode, Place};
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::{ApiError, ApiResult, ApiState, Auth};

/// Places hold where people live, so reading them needs `users:read` too.
fn may_read(auth: &Auth) -> Result<(), ApiError> {
    auth.require(Scope::CharacterRead)?;
    auth.require(Scope::UsersRead)
}

/// A place with its scenes, and `user` when it is a user's home, as before
/// contacts.
async fn out(s: &ApiState, p: Place) -> Value {
    let scenes = s.engine.scenes_at(&p.id);
    let user = match p.contact {
        Some(k) => s
            .engine
            .contact(k)
            .await
            .ok()
            .flatten()
            .and_then(|k| k.user_id),
        None => None,
    };
    let mut v = serde_json::to_value(&p).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        o.insert("scenes".into(), json!(scenes));
        if let Some(u) = user {
            o.insert("user".into(), json!(u));
        }
    }
    v
}

pub async fn list(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    may_read(&auth)?;
    let mut list = Vec::new();
    for p in s.engine.places() {
        list.push(out(&s, p).await);
    }
    to_json(list)
}

pub async fn get_one(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    may_read(&auth)?;
    let p = s
        .engine
        .place(&id)
        .ok_or_else(|| Error::not_found(format!("place {id}")))?;
    Ok(Json(out(&s, p).await))
}

pub async fn create(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<PlaceInput>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    let p = s.engine.place_create(b).await?;
    Ok(Json(out(&s, p).await))
}

pub async fn update(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
    Json(b): Json<PlaceInput>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    let p = s.engine.place_update(&id, b).await?;
    Ok(Json(out(&s, p).await))
}

pub async fn remove(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    if !s.engine.place_delete(&id).await? {
        return Err(ApiError(Error::not_found(format!("place {id}"))));
    }
    to_json(json!({ "deleted": true }))
}

/// Lookups left today, the router, and the attribution to show.
pub async fn usage(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    let u = s.engine.travel_usage().await;
    let mut v = serde_json::to_value(u).map_err(Error::from)?;
    if let Some(o) = v.as_object_mut() {
        o.insert(
            "attribution".into(),
            json!([
                {"name": "Transitous", "url": "https://transitous.org/sources/"},
                {"name": "OpenStreetMap contributors", "url": "https://www.openstreetmap.org/copyright"},
            ]),
        );
    }
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct GeoQuery {
    q: String,
}

pub async fn geocode(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<GeoQuery>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    to_json(s.engine.geocode(&q.q).await?)
}

#[derive(Deserialize)]
pub struct RouteBody {
    #[serde(default)]
    from: Option<String>,
    to: String,
    #[serde(default)]
    mode: Option<String>,
    /// RFC 3339 or a time of day like `18:30`.
    #[serde(default)]
    depart_at: Option<String>,
    /// `her` (default) or `on_foot`, someone with no vehicle and no pass.
    #[serde(default)]
    means: Option<String>,
    /// Save an address that was looked up as a place, as her tool does.
    #[serde(default)]
    learn: bool,
}

/// What she would get from `travel_time`, with the text she reads.
pub async fn route(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<RouteBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    let cfg = s.engine.config();
    let tz = cfg.character.tz();
    let mode = match b.mode.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => Some(
            Mode::parse(m).ok_or_else(|| Error::invalid(format!("unknown way to travel `{m}`")))?,
        ),
        None => None,
    };
    let means = match b.means.as_deref() {
        None | Some("her") => cfg.character.travel,
        Some("on_foot") => TravelMeans::ON_FOOT,
        Some(other) => {
            return Err(ApiError(Error::invalid(format!(
                "means `{other}` is not her or on_foot"
            ))));
        }
    };
    let now = s.engine.now();
    let depart_at = b
        .depart_at
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .map(|t| {
            oshi_runtime::whereabouts::parse_until(t, now, tz)
                .ok_or_else(|| Error::invalid(format!("`{t}` is not a time")))
        })
        .transpose()?;
    let req = TripRequest {
        from: b.from.filter(|f| !f.trim().is_empty()),
        to: b.to,
        mode,
        depart_at,
        means,
        learn: b.learn,
    };
    // People's homes as the owner knows them, for keys that may read people.
    let who = if auth.0.has(Scope::UsersRead) {
        Asker::owner()
    } else {
        Asker::anyone()
    };
    let j = s
        .engine
        .journey(req, &who)
        .await
        .map_err(|e| Error::invalid(e.sentence()))?;
    let mut text = oshi_travel::route::text(&j, tz);
    if let Some(n) = &j.note {
        text = format!("{n}\n{text}");
    }
    let mut v = serde_json::to_value(&j).map_err(Error::from)?;
    if let Some(o) = v.as_object_mut() {
        o.insert("text".into(), json!(text));
    }
    Ok(Json(v))
}
