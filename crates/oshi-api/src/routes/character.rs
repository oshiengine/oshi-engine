use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::NaiveDate;
use oshi_core::Error;
use oshi_core::character::CharacterProfile;
use oshi_core::ids::{MemoryId, StanceId, UserId};
use oshi_core::scope::{AccessLevel, Scope};
use oshi_store::{MemoryKind, MemoryQuery};
use serde::Deserialize;
use serde_json::{Value, json};

use super::people::TextBody;
use super::to_json;
use crate::{ApiResult, ApiState, Auth};

/// People chatting with her (user keys) see her, not how she is made.
fn is_chat_client(auth: &Auth) -> bool {
    matches!(auth.0.level, AccessLevel::User | AccessLevel::Module)
}

pub async fn get_personality(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    if is_chat_client(&auth) {
        return Err(crate::ApiError(Error::forbidden(
            "the personality is for the owner and admins",
        )));
    }
    to_json(json!({ "text": s.engine.personality() }))
}

pub async fn put_personality(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<TextBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    s.engine.set_personality(&b.text)?;
    to_json(json!({ "saved": true }))
}

pub async fn get_profile(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    let p = s.engine.config().character;
    if is_chat_client(&auth) {
        // Her name and where she lives; the tuning knobs stay private.
        return to_json(json!({ "name": p.name, "timezone": p.timezone }));
    }
    to_json(p)
}

/// Puts the fields of `patch` onto `base`. Objects merge key by key;
/// lists, values and `null` replace. A key `base` lacks is refused, so a
/// typo is not dropped without a word.
fn merge_into(base: &mut Value, patch: Value, path: &str) -> Result<(), Error> {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                let at = format!("{path}.{k}");
                let slot = b
                    .get_mut(&k)
                    .ok_or_else(|| Error::invalid(format!("unknown field `{at}`")))?;
                merge_into(slot, v, &at)?;
            }
            Ok(())
        }
        (slot, v) => {
            *slot = v;
            Ok(())
        }
    }
}

/// Changes the fields in the body and keeps the rest. Env-locked fields
/// keep their value and are listed in `locked_ignored`.
pub async fn put_profile(
    State(s): State<ApiState>,
    auth: Auth,
    Json(patch): Json<Value>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    if !patch.is_object() {
        return Err(crate::ApiError(Error::invalid(
            "the profile must be a JSON object",
        )));
    }
    let mut cfg = s.engine.config();
    let mut merged = serde_json::to_value(&cfg.character).map_err(Error::from)?;
    merge_into(&mut merged, patch, "character")?;
    cfg.character = serde_json::from_value::<CharacterProfile>(merged)
        .map_err(|e| Error::invalid(format!("profile: {e}")))?;
    let applied = s.engine.apply_config(cfg).await?;
    to_json(json!({ "saved": true, "locked_ignored": applied.locked_ignored }))
}

pub async fn emotion(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    let e = s.engine.emotion();
    let (p, a, d) = e.pad();
    to_json(
        json!({ "state": e, "description": e.describe(), "pad": { "pleasure": p, "arousal": a, "dominance": d } }),
    )
}

#[derive(Deserialize)]
pub struct DateQuery {
    date: Option<NaiveDate>,
}

pub async fn life(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<DateQuery>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterRead)?;
    // People see her day through the calendar feed, which follows
    // `calendar.her_feed`.
    auth.require_not_user()?;
    let tz = s.engine.config().character.tz();
    let date = q
        .date
        .unwrap_or_else(|| s.engine.now().with_timezone(&tz).date_naive());
    let plan = s.engine.day_plan(date);
    let (from, to) = (plan.start(), plan.end());
    // Who she invited and their answers are for keys that read users.
    let people = auth.0.require(Scope::UsersRead).is_ok();
    let activities: Vec<_> = match (from, to) {
        (Some(f), Some(t)) => s
            .engine
            .activities_between(f, t)
            .await?
            .iter()
            .map(|a| {
                let mut v = s.engine.activity_view(a);
                if !people && let Some(e) = v.event.as_mut() {
                    e.guests.clear();
                }
                v
            })
            .collect(),
        _ => Vec::new(),
    };
    to_json(json!({
        "plan": plan,
        "now": s.engine.describe_now(),
        "activities": activities,
    }))
}

pub async fn presence(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::StatusRead)?;
    to_json(s.engine.presence_all())
}

pub async fn get_short(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::MemoryRead)?;
    to_json(json!({ "text": s.engine.short_memory()? }))
}

pub async fn put_short(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<TextBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::MemoryWrite)?;
    to_json(json!({ "text": s.engine.set_short_memory(&b.text)? }))
}

#[derive(Deserialize)]
pub struct MemQuery {
    user: Option<UserId>,
    kind: Option<String>,
    q: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

pub async fn list_memories(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<MemQuery>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::MemoryRead)?;
    let list = s
        .engine
        .memories(MemoryQuery {
            user_id: q.user,
            include_global: false,
            kind: q.kind.as_deref().map(MemoryKind::parse),
            text: q.q,
            limit: q.limit.unwrap_or(50).min(500),
            offset: q.offset.unwrap_or(0),
        })
        .await?;
    to_json(list)
}

#[derive(Deserialize)]
pub struct RecallQuery {
    q: String,
    user: Option<UserId>,
    k: Option<usize>,
}

pub async fn recall(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<RecallQuery>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::MemoryRead)?;
    to_json(
        s.engine
            .recall(&q.q, q.user, q.k.unwrap_or(8).min(50))
            .await?,
    )
}

pub async fn forget(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<MemoryId>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::MemoryWrite)?;
    to_json(json!({ "deleted": s.engine.forget(id).await? }))
}

#[derive(Deserialize)]
pub struct UserQuery {
    user: Option<UserId>,
}

pub async fn stances(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<UserQuery>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::MemoryRead)?;
    let now = s.engine.now();
    let list: Vec<Value> = s
        .engine
        .stances(q.user)
        .into_iter()
        .map(|st| {
            let locked = st.is_locked(now);
            let remaining = st.remaining(now).map(|d| d.num_seconds());
            let label = st.agreement_label();
            json!({ "stance": st, "locked": locked, "remaining_secs": remaining, "label": label })
        })
        .collect();
    to_json(list)
}

pub async fn delete_stance(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<StanceId>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::MemoryWrite)?;
    to_json(json!({ "deleted": s.engine.delete_stance(id)? }))
}
