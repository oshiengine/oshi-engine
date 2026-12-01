//! Her own events: list, today's roll, plan one now, change, delete.
//! Events name the people she invites and their answers, so these routes
//! are for the owner and admins; user keys are refused.

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use oshi_core::Error;
use oshi_core::ids::{ActivityId, ContactId};
use oshi_core::scope::Scope;
use oshi_runtime::activities;
use oshi_runtime::life_events::{EventPatch, GuestStatus, PlanTrigger};
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::{ApiError, ApiResult, ApiState, Auth};

fn may_read(auth: &Auth) -> Result<(), ApiError> {
    auth.require(Scope::CharacterRead)?;
    auth.require(Scope::UsersRead)?;
    auth.require_not_user()
}

fn may_write(auth: &Auth) -> Result<(), ApiError> {
    auth.require(Scope::CharacterWrite)?;
    auth.require(Scope::UsersRead)?;
    auth.require_not_user()
}

#[derive(Deserialize)]
pub struct ListQuery {
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    /// One local day instead of `from` and `to`.
    date: Option<NaiveDate>,
}

/// `GET /v1/character/events`: her events overlapping the range (default:
/// two weeks back to two weeks ahead), soonest first, with today's roll.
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
            q.from.unwrap_or(now - Duration::days(14)),
            q.to.unwrap_or(now + Duration::days(14)),
        ),
    };
    if to <= from || to - from > Duration::days(400) {
        return Err(ApiError(Error::invalid(
            "from must be before to, at most 400 days apart",
        )));
    }
    let mut list: Vec<_> = s
        .engine
        .activities_between(from, to)
        .await?
        .iter()
        .filter(|a| a.is_event())
        .map(|a| s.engine.activity_view(a))
        .collect();
    list.sort_by_key(|v| v.activity.start);
    let roll = s.engine.event_roll_today().await;
    let cfg = s.engine.config().life;
    to_json(json!({
        "now": now,
        "events": list,
        "roll": roll,
        "enabled": cfg.enabled && cfg.events,
        "per_week": cfg.events_per_week,
        "max_per_week": cfg.max_events_per_week,
    }))
}

/// `GET /v1/character/events/{id}`: one event.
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
        .filter(|a| a.is_event())
        .ok_or_else(|| Error::not_found(format!("event {id}")))?;
    to_json(s.engine.activity_view(&a))
}

/// `POST /v1/character/events`: she plans one now, as if her roll said so.
/// Answers with the event, or why there is none.
pub async fn plan(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    may_write(&auth)?;
    to_json(s.engine.plan_event(PlanTrigger::Owner).await?)
}

#[derive(Deserialize)]
pub struct Answer {
    contact_id: ContactId,
    status: String,
}

#[derive(Deserialize)]
pub struct ChangeBody {
    title: Option<String>,
    /// RFC 3339 or text like `21:00`.
    at: Option<String>,
    minutes: Option<u32>,
    note: Option<String>,
    #[serde(default)]
    cancel: bool,
    #[serde(default)]
    answers: Vec<Answer>,
}

/// `PATCH /v1/character/events/{id}`: moves, resizes, renames, cancels;
/// sets the note and answers by hand.
pub async fn change(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ActivityId>,
    Json(b): Json<ChangeBody>,
) -> ApiResult<Json<Value>> {
    may_write(&auth)?;
    let tz = s.engine.config().character.tz();
    let now = s.engine.now();
    let at = match b.at.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
        Some(a) => Some(
            activities::parse_when(a, now, tz)
                .ok_or_else(|| Error::invalid(format!("`{a}` is not a time still to come")))?,
        ),
        None => None,
    };
    let mut answers = Vec::new();
    for a in b.answers {
        let st = GuestStatus::parse(&a.status)
            .filter(|s| {
                matches!(
                    s,
                    GuestStatus::Yes | GuestStatus::No | GuestStatus::Maybe | GuestStatus::Invited
                )
            })
            .ok_or_else(|| Error::invalid("status: yes, no, maybe or invited"))?;
        answers.push((a.contact_id, st));
    }
    let (a, notes) = s
        .engine
        .change_event(
            id,
            EventPatch {
                title: b.title,
                at,
                minutes: b.minutes,
                note: b.note,
                cancel: b.cancel,
                answers,
            },
        )
        .await?;
    to_json(json!({ "event": s.engine.activity_view(&a), "notes": notes }))
}

/// `DELETE /v1/character/events/{id}`: removes it, its activity and guests.
pub async fn delete(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ActivityId>,
) -> ApiResult<Json<Value>> {
    may_write(&auth)?;
    if !s.engine.delete_event(id).await? {
        return Err(ApiError(Error::not_found(format!("event {id}"))));
    }
    to_json(json!({ "deleted": id }))
}
