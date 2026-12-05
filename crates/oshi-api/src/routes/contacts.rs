//! Contacts: every person she knows, users and the people of her life.

use axum::Json;
use axum::extract::{Path, Query, State};
use oshi_core::Error;
use oshi_core::ids::{ContactId, MemoryId, UserId};
use oshi_core::platform::ChatKind;
use oshi_core::scope::{AccessLevel, Scope};
use oshi_core::user::UserRole;
use oshi_runtime::contacts::{Asker, ContactPatch, ContactView, match_score};
use oshi_store::Contact;
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::{ApiError, ApiResult, ApiState, Auth};

/// A view as JSON, without her notes when the key may not read memory,
/// without a user's calendar below admins (as `/v1/calendars`), and with
/// the user's presence.
fn out(s: &ApiState, auth: &Auth, v: ContactView) -> Value {
    let user = v.contact.user_id;
    let mut j = serde_json::to_value(&v).unwrap_or_default();
    if let Some(o) = j.as_object_mut() {
        if !auth.0.has(Scope::MemoryRead) {
            o.insert("notes".into(), Value::Null);
        }
        if auth.0.level < AccessLevel::Admin {
            o.insert("events".into(), json!([]));
        }
        if let Some(u) = user {
            o.insert("presence".into(), json!(s.engine.presence_of(u)));
        }
    }
    j
}

/// Contacts hold homes, birthdays and the people she heard of in private
/// chats. No module needs them, so module keys are refused here even with
/// `users:read`, which they get to find who a chat is with.
fn people(auth: &Auth) -> Result<(), ApiError> {
    if auth.0.level == AccessLevel::Module {
        return Err(ApiError(Error::forbidden(
            "module keys cannot read contacts",
        )));
    }
    Ok(())
}

async fn load(s: &ApiState, id: ContactId) -> ApiResult<Contact> {
    Ok(s.engine
        .contact(id)
        .await?
        .ok_or_else(|| Error::not_found(format!("contact {id}")))?)
}

/// Only the owner changes the owner's contact, as with the user.
async fn may_change(s: &ApiState, auth: &Auth, k: &Contact) -> ApiResult<()> {
    auth.require(Scope::UsersWrite)?;
    if let Some(u) = k.user_id
        && auth.0.level < AccessLevel::Owner
    {
        let owner = s
            .engine
            .db()
            .call(move |c| oshi_store::users::get(c, &u))
            .await?
            .is_some_and(|u| u.role == UserRole::Owner);
        if owner {
            return Err(ApiError(Error::forbidden(
                "only the owner can change the owner's contact",
            )));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    q: Option<String>,
    /// `users`, `people` (not users) or `all`.
    #[serde(default)]
    kind: Option<String>,
}

pub async fn list(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    people(&auth)?;
    auth.require(Scope::UsersRead)?;
    let text = q.q.unwrap_or_default();
    let text = text.trim();
    let mut list = Vec::new();
    for k in s.engine.contact_list().await? {
        let keep = match q.kind.as_deref() {
            Some("users") => k.user_id.is_some(),
            Some("people") => k.user_id.is_none(),
            _ => true,
        };
        let found = text.is_empty()
            || match_score(&k, text) > 0
            || k.relation.to_lowercase().contains(&text.to_lowercase());
        if keep && found {
            let v = s.engine.contact_view(k).await?;
            list.push(out(&s, &auth, v));
        }
    }
    to_json(list)
}

pub async fn get_one(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ContactId>,
) -> ApiResult<Json<Value>> {
    people(&auth)?;
    auth.require(Scope::UsersRead)?;
    let k = load(&s, id).await?;
    let v = s.engine.contact_view(k).await?;
    Ok(Json(out(&s, &auth, v)))
}

pub async fn create(
    State(s): State<ApiState>,
    auth: Auth,
    Json(b): Json<ContactPatch>,
) -> ApiResult<Json<Value>> {
    people(&auth)?;
    auth.require(Scope::UsersWrite)?;
    if b.notes.is_some() {
        auth.require(Scope::MemoryWrite)?;
    }
    let k = s.engine.contact_create(b).await?;
    let v = s.engine.contact_view(k).await?;
    Ok(Json(out(&s, &auth, v)))
}

pub async fn update(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ContactId>,
    Json(b): Json<ContactPatch>,
) -> ApiResult<Json<Value>> {
    people(&auth)?;
    let k = load(&s, id).await?;
    may_change(&s, &auth, &k).await?;
    if b.notes.is_some() {
        auth.require(Scope::MemoryWrite)?;
    }
    let k = s.engine.contact_update(id, b).await?;
    let v = s.engine.contact_view(k).await?;
    Ok(Json(out(&s, &auth, v)))
}

pub async fn remove(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ContactId>,
) -> ApiResult<Json<Value>> {
    people(&auth)?;
    auth.require(Scope::UsersWrite)?;
    if !s.engine.contact_delete(id).await? {
        return Err(ApiError(Error::not_found(format!("contact {id}"))));
    }
    to_json(json!({ "deleted": true }))
}

pub async fn get_notes(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ContactId>,
) -> ApiResult<Json<Value>> {
    people(&auth)?;
    auth.require(Scope::UsersRead)?;
    auth.require(Scope::MemoryRead)?;
    to_json(json!({ "text": load(&s, id).await?.notes }))
}

#[derive(Deserialize)]
pub struct TextBody {
    text: String,
}

pub async fn put_notes(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ContactId>,
    Json(b): Json<TextBody>,
) -> ApiResult<Json<Value>> {
    people(&auth)?;
    let k = load(&s, id).await?;
    may_change(&s, &auth, &k).await?;
    auth.require(Scope::MemoryWrite)?;
    to_json(json!({ "text": s.engine.set_contact_notes(id, &b.text).await? }))
}

#[derive(Deserialize)]
pub struct MemQuery {
    #[serde(default)]
    limit: Option<usize>,
}

pub async fn memories(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ContactId>,
    Query(q): Query<MemQuery>,
) -> ApiResult<Json<Value>> {
    people(&auth)?;
    auth.require(Scope::UsersRead)?;
    auth.require(Scope::MemoryRead)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let k = load(&s, id).await?;
    let linked = s
        .engine
        .db()
        .call(move |c| oshi_store::contacts::linked_memories(c, &id))
        .await?;
    let list: Vec<Value> = s
        .engine
        .contact_memories(k.id, limit)
        .await?
        .into_iter()
        .map(|m| {
            let tied = linked.contains(&m.id);
            let mut v = serde_json::to_value(&m).unwrap_or_default();
            if let Some(o) = v.as_object_mut() {
                // About the user themselves, or tied to them by name.
                o.insert("linked".into(), json!(tied));
            }
            v
        })
        .collect();
    to_json(list)
}

#[derive(Deserialize)]
pub struct LinkBody {
    memory_id: MemoryId,
}

pub async fn link_memory(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ContactId>,
    Json(b): Json<LinkBody>,
) -> ApiResult<Json<Value>> {
    people(&auth)?;
    auth.require(Scope::MemoryWrite)?;
    load(&s, id).await?;
    if !s.engine.contact_link_memory(id, b.memory_id).await? {
        return Err(ApiError(Error::not_found(format!(
            "memory {}",
            b.memory_id
        ))));
    }
    to_json(json!({ "linked": true }))
}

pub async fn unlink_memory(
    State(s): State<ApiState>,
    auth: Auth,
    Path((id, memory)): Path<(ContactId, MemoryId)>,
) -> ApiResult<Json<Value>> {
    people(&auth)?;
    auth.require(Scope::MemoryWrite)?;
    to_json(json!({ "removed": s.engine.contact_unlink_memory(id, memory).await? }))
}

#[derive(Deserialize)]
pub struct LookupQuery {
    name: String,
    /// Asked in a private chat with this user; without it, as the owner.
    #[serde(default, rename = "as")]
    as_user: Option<UserId>,
    /// `group` asks as in a group chat.
    #[serde(default)]
    chat: Option<String>,
}

/// What `look_up_person` answers, asked by someone.
pub async fn lookup(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<LookupQuery>,
) -> ApiResult<Json<Value>> {
    people(&auth)?;
    auth.require(Scope::UsersRead)?;
    auth.require(Scope::MemoryRead)?;
    let kind = match q.chat.as_deref() {
        Some("group") => ChatKind::Group,
        _ => ChatKind::Private,
    };
    let text = match q.as_user {
        Some(u) => {
            let user = s
                .engine
                .db()
                .call(move |c| oshi_store::users::get(c, &u))
                .await?
                .ok_or_else(|| Error::not_found(format!("user {u}")))?;
            s.engine.look_up(kind, Some(&user), &q.name).await
        }
        None => {
            let who = Asker {
                private: kind == ChatKind::Private,
                ..Asker::owner()
            };
            s.engine.look_up_as(&who, &q.name).await
        }
    };
    to_json(json!({ "text": text }))
}
