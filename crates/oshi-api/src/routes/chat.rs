use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, Utc};
use oshi_core::Error;
use oshi_core::ids::ChatId;
use oshi_core::message::{InboundMessage, Receipt};
use oshi_core::scope::{AccessLevel, Scope};
use oshi_core::tool::ToolResult;
use oshi_core::user::UserRole;
use oshi_runtime::Sender;
use oshi_store::{chats, users};
use serde::Deserialize;
use serde_json::{Value, json};

use super::to_json;
use crate::{ApiError, ApiResult, ApiState, Auth};

pub async fn inbound(
    State(s): State<ApiState>,
    auth: Auth,
    Json(mut msg): Json<InboundMessage>,
) -> ApiResult<Json<Receipt>> {
    auth.require(Scope::ChatSend)?;
    let p = &auth.0;
    let sender = match (p.level, &p.module_id, p.user_id) {
        (AccessLevel::Module, Some(module_id), _) => {
            let serves = s.engine.modules().iter().any(|m| {
                &m.hello.module_id == module_id && m.hello.platforms.contains(&msg.platform)
            });
            if !serves {
                return Err(ApiError(Error::forbidden(format!(
                    "module `{module_id}` did not register platform `{}`; call /v1/modules/hello first",
                    msg.platform
                ))));
            }
            Sender::Module(module_id.clone())
        }
        // Browser clients of UI parts (novel) post as their user, admins too.
        (_, _, Some(user_id))
            if p.level == AccessLevel::User || s.engine.is_client_platform(&msg.platform) =>
        {
            msg.sender.id = user_id.to_string();
            Sender::User(user_id)
        }
        (level, _, _) if level >= AccessLevel::Admin => Sender::Admin,
        _ => return Err(ApiError(Error::forbidden("this key cannot send messages"))),
    };
    Ok(Json(s.engine.receive(sender, msg).await?))
}

pub async fn list_chats(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::ChatRead)?;
    let user = auth.0.user_id.filter(|_| !auth.0.is_admin());
    let list = s.engine.db().call(|c| chats::list(c)).await?;
    let list: Vec<_> = list
        .into_iter()
        .filter(|c| user.is_none() || c.user_id == user)
        .collect();
    to_json(list)
}

/// `DELETE /v1/chats/{id}`: the chat, its messages, the memories written
/// from it and files sent only there. Needs `users:write` and
/// `memory:write`; only the owner deletes the owner's chats.
pub async fn delete_chat(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ChatId>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::UsersWrite)?;
    auth.require(Scope::MemoryWrite)?;
    let owner_chat = s
        .engine
        .db()
        .call(move |c| {
            let Some(chat) = chats::get(c, &id)? else {
                return Ok(None);
            };
            let owner = match chat.user_id {
                Some(u) => users::get(c, &u)?.is_some_and(|u| u.role == UserRole::Owner),
                None => false,
            };
            Ok(Some(owner))
        })
        .await?
        .ok_or_else(|| Error::not_found("chat"))?;
    if owner_chat && auth.0.level < AccessLevel::Owner {
        return Err(ApiError(Error::forbidden(
            "only the owner can delete the owner's chats",
        )));
    }
    let removed = s.engine.delete_chat(id).await?;
    to_json(json!({ "deleted": true, "removed": removed }))
}

#[derive(Deserialize)]
pub struct PageQuery {
    before: Option<DateTime<Utc>>,
    limit: Option<usize>,
}

pub async fn chat_messages(
    State(s): State<ApiState>,
    auth: Auth,
    Path(id): Path<ChatId>,
    Query(q): Query<PageQuery>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ChatRead)?;
    let chat = s
        .engine
        .db()
        .call(move |c| chats::get(c, &id))
        .await?
        .ok_or_else(|| Error::not_found("chat"))?;
    if !auth.0.is_admin() && auth.0.user_id.is_some() && chat.user_id != auth.0.user_id {
        return Err(ApiError(Error::forbidden("not your chat")));
    }
    let limit = q.limit.unwrap_or(50).min(500);
    let before = q.before;
    let msgs = s
        .engine
        .db()
        .call(move |c| chats::page(c, &id, before, limit))
        .await?;
    // Engine notes are internal and never leave the server.
    let msgs: Vec<_> = msgs.into_iter().filter(|m| m.is_memorable()).collect();
    Ok(Json(json!({ "chat": chat, "messages": msgs })))
}

pub async fn list_tools(State(s): State<ApiState>, auth: Auth) -> ApiResult<Json<Value>> {
    auth.require(Scope::StatusRead)?;
    to_json(s.engine.tools())
}

#[derive(Deserialize)]
pub struct CommandsQuery {
    locale: Option<String>,
}

/// Commands the engine answers in chats, for platform command menus.
pub async fn list_commands(
    State(s): State<ApiState>,
    _auth: Auth,
    Query(q): Query<CommandsQuery>,
) -> ApiResult<Json<Value>> {
    to_json(s.engine.commands(q.locale.as_deref()))
}

pub async fn tool_result(
    State(s): State<ApiState>,
    auth: Auth,
    Json(result): Json<ToolResult>,
) -> ApiResult<Json<Value>> {
    auth.require(Scope::ToolsProvide)?;
    s.engine.tool_result(result)?;
    Ok(Json(json!({ "ok": true })))
}
