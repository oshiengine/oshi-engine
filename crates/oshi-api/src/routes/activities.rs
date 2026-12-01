//! Her activities: list, history per day, create, change, cancel.

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use oshi_core::Error;
use oshi_core::ids::{ActivityId, ContactId};
use oshi_core::scope::Scope;
use oshi_life::{ActivityStatus, DecidedBy, Decider, PlannedActivity};
use oshi_runtime::activities::{self, ActivityChange, ActivityInput};
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::{ApiError, ApiResult, ApiState, Auth};

/// An activity for a key; who she invited to her events needs users:read.
fn view_for(s: &ApiState, auth: &Auth, a: &PlannedActivity) -> Value {
    let mut v = s.engine.activity_view(a);
    if auth.require(Scope::UsersRead).is_err()
        && let Some(e) = v.event.as_mut()
    {
        e.guests.clear();
    }
    serde_json::to_value(v).unwrap_or(Value::Null)
}

/// Activities name who comes along, so reading them needs `users:read`
/// too, and user keys are refused.
fn may_read(auth: &Auth) -> Result<(), ApiError> {
    auth.require(Scope::CharacterRead)?;
    auth.require(Scope::UsersRead)?;
    auth.require_not_user()
}

#[derive(Deserialize)]
pub struct ListQuery {
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    /// One local day instead of `from` and `to`.
    date: Option<NaiveDate>,
    status: Option<String>,
}

/// `GET /v1/activities`: the one running now, and those overlapping the
/// range (default: yesterday to two weeks ahead).
pub async fn list(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    may_read(&auth)?;
    let now = s.engine.now();
    let (from, to) = match q.date {
        Some(d) => {
            let plan = s.engine.day_plan(d);
            (
                plan.start().unwrap_or(now),
                plan.end().unwrap_or(now + Duration::days(1)),
            )
        }
        None => (
            q.from.unwrap_or(now - Duration::days(1)),
            q.to.unwrap_or(now + Duration::days(activities::MAX_AHEAD_DAYS)),
        ),
    };
    if to <= from || to - from > Duration::days(400) {
        return Err(ApiError(Error::invalid(
            "from must be before to, at most 400 days apart",
        )));
    }
    let want = match q.status.as_deref() {
        None | Some("") => None,
        Some(x) => Some(
            ActivityStatus::parse(x)
                .ok_or_else(|| Error::invalid("status: planned, running, done or cancelled"))?,
        ),
    };
    let list: Vec<_> = s
        .engine
        .activities_between(from, to)
        .await?
        .iter()
        .map(|a| s.engine.activity_view(a))
        .filter(|v| want.is_none_or(|w| v.activity.status == w))
        .collect();
    let current = s
        .engine
        .current_activity()
        .map(|a| s.engine.activity_view(&a));
    to_json(json!({ "now": now, "current": current, "activities": list }))
}

pub async fn get_one(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ActivityId>,
) -> ApiResult<Json<Value>> {
    may_read(&auth)?;
    let a = s
        .engine
        .activity(id)
        .await?
        .ok_or_else(|| Error::not_found(format!("activity {id}")))?;
    to_json(s.engine.activity_view(&a))
}

#[derive(Deserialize)]
pub struct DayQuery {
    date: Option<NaiveDate>,
}

/// `GET /v1/activities/history`: one day as she lived it, plan blocks and
/// activities together.
pub async fn history(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<DayQuery>,
) -> ApiResult<Json<Value>> {
    may_read(&auth)?;
    let tz = s.engine.config().character.tz();
    let date = q
        .date
        .unwrap_or_else(|| s.engine.now().with_timezone(&tz).date_naive());
    let entries = s.engine.day_history(date).await?;
    to_json(json!({ "date": date, "now": s.engine.now(), "entries": entries }))
}

#[derive(Deserialize)]
pub struct StepIn {
    title: String,
    minutes: u32,
}

#[derive(Deserialize)]
pub struct CreateBody {
    title: String,
    kind: String,
    /// How long she is there, without the trips; default by kind.
    minutes: Option<u32>,
    /// RFC 3339, or text like `20:00` or `tomorrow 18:30`; unset: now.
    at: Option<String>,
    place: Option<String>,
    /// Contact ids; a user's id is their contact's.
    #[serde(default)]
    with: Vec<ContactId>,
    #[serde(default)]
    steps: Vec<StepIn>,
}

/// `POST /v1/activities`: plans one, or starts it now without `at`.
pub async fn create(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<CreateBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    let tz = s.engine.config().character.tz();
    let now = s.engine.now();
    let kind = activities::parse_kind(&b.kind)
        .ok_or_else(|| Error::invalid(format!("unknown kind `{}`", b.kind)))?;
    let at = match b.at.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
        Some(a) => Some(
            activities::parse_when(a, now, tz)
                .ok_or_else(|| Error::invalid(format!("`{a}` is not a time still to come")))?,
        ),
        None => None,
    };
    let input = ActivityInput {
        title: b.title,
        kind,
        minutes: b
            .minutes
            .filter(|m| *m > 0)
            .map(|m| m.clamp(1, activities::MAX_MINUTES))
            .unwrap_or_else(|| default_minutes(kind)),
        at,
        place: b.place,
        with: b.with,
        steps: b
            .steps
            .into_iter()
            .map(|st| (st.title, st.minutes.clamp(1, activities::MAX_MINUTES)))
            .collect(),
        decided_by: DecidedBy {
            by: Decider::Admin,
            user_id: auth.0.user_id,
            chat_id: None,
            platform: None,
        },
        geocode: true,
    };
    let (a, notes) = s
        .engine
        .plan_activity(input)
        .await
        .map_err(|e| e.into_error(tz))?;
    to_json(json!({ "activity": view_for(&s, &auth, &a), "notes": notes }))
}

fn default_minutes(kind: oshi_life::Activity) -> u32 {
    activities::TOOL_KINDS
        .iter()
        .find(|(k, _)| *k == kind)
        .map_or(60, |(_, m)| *m)
}

#[derive(Deserialize)]
pub struct ChangeBody {
    title: Option<String>,
    /// RFC 3339 or text like `21:00`.
    at: Option<String>,
    minutes: Option<u32>,
    step: Option<usize>,
    #[serde(default)]
    cancel: bool,
}

/// `PATCH /v1/activities/{id}`: moves, resizes, renames; with `step` only
/// that part; `cancel` calls it (or the part) off.
pub async fn change(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ActivityId>,
    Json(b): Json<ChangeBody>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    let tz = s.engine.config().character.tz();
    let now = s.engine.now();
    let at = match b.at.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
        Some(a) => Some(
            activities::parse_when(a, now, tz)
                .ok_or_else(|| Error::invalid(format!("`{a}` is not a time still to come")))?,
        ),
        None => None,
    };
    let (a, what) = s
        .engine
        .change_activity(
            id,
            ActivityChange {
                title: b.title,
                at,
                minutes: b.minutes,
                step: b.step,
                cancel: b.cancel,
            },
        )
        .await
        .map_err(|e| e.into_error(tz))?;
    to_json(json!({ "activity": view_for(&s, &auth, &a), "notes": [what] }))
}

/// `DELETE /v1/activities/{id}`: cancels a planned one, stops a running one.
pub async fn cancel(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ActivityId>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::CharacterWrite)?;
    let tz = s.engine.config().character.tz();
    let (a, what) = s
        .engine
        .change_activity(
            id,
            ActivityChange {
                cancel: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|e| e.into_error(tz))?;
    to_json(json!({ "activity": view_for(&s, &auth, &a), "notes": [what] }))
}
