//! `GET /v1/events`: WebSocket event stream.
//!
//! Server → client: one JSON `EventEnvelope` per text frame.
//! Client → server: `{"type":"ping","t":<client ms>}` is answered with
//! `{"type":"pong","t":<client ms>,"server":<server ms>}` so clients can
//! estimate their clock offset (Live2D animations start on server time).
//!
//! `?mine=true` limits a key bound to a user to what that user's own
//! clients get, also for admin and owner keys. Novel and chat clients
//! signed in as the owner use it.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::Response;
use oshi_auth::Principal;
use oshi_core::event::{Audience, EngineEvent, EventEnvelope};
use oshi_core::scope::{AccessLevel, Scope};
use serde_json::json;

use crate::{ApiResult, ApiState, Auth};

#[derive(serde::Deserialize)]
pub struct StreamQuery {
    #[serde(default)]
    mine: bool,
}

pub async fn stream(
    State(s): State<ApiState>,
    auth: Auth,
    Query(q): Query<StreamQuery>,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    auth.require(Scope::EventsSubscribe)?;
    let mut principal = auth.0;
    if q.mine && principal.user_id.is_some() && principal.level != AccessLevel::Module {
        principal.level = AccessLevel::User;
    }
    Ok(ws.on_upgrade(move |socket| run(s, principal, socket)))
}

fn visible(s: &ApiState, p: &Principal, env: &EventEnvelope) -> bool {
    if p.is_admin() {
        return true;
    }
    match &env.audience {
        Audience::All => true,
        Audience::Admin => false,
        Audience::Module(id) => p.module_id.as_deref() == Some(id.as_str()),
        Audience::User(uid) => p.user_id == Some(*uid),
        Audience::Platform(platform) => match p.level {
            AccessLevel::Module => p.module_id.as_ref().is_some_and(|mid| {
                s.engine
                    .modules()
                    .iter()
                    .any(|m| &m.hello.module_id == mid && m.hello.platforms.contains(platform))
            }),
            // A user's clients see what is sent to them, typing in their
            // private chats (the external id is theirs on client
            // platforms) and her presence.
            AccessLevel::User => match &env.event {
                EngineEvent::MessageOutbound { user_id, .. } => {
                    user_id.is_some() && *user_id == p.user_id
                }
                EngineEvent::Typing {
                    external_chat_id, ..
                } => p
                    .user_id
                    .is_some_and(|u| u.to_string() == *external_chat_id),
                EngineEvent::Presence { .. } => true,
                _ => false,
            },
            _ => false,
        },
    }
}

async fn run(s: ApiState, p: Principal, mut socket: WebSocket) {
    let mut rx = s.engine.events().subscribe();
    let module = p
        .module_id
        .clone()
        .filter(|_| p.level == AccessLevel::Module);
    if let Some(m) = &module
        && let Ok(mut streams) = s.module_streams.lock()
    {
        *streams.entry(m.clone()).or_default() += 1;
    }
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Ok(env) => {
                    if !visible(&s, &p, &env) {
                        continue;
                    }
                    let Ok(text) = serde_json::to_string(&env) else { continue };
                    if socket.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    let note = json!({ "type": "lagged", "missed": n }).to_string();
                    if socket.send(Message::Text(note.into())).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Text(t))) => {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(t.as_str())
                        && v.get("type").and_then(|x| x.as_str()) == Some("ping")
                    {
                        let pong = json!({
                            "type": "pong",
                            "t": v.get("t").cloned().unwrap_or_default(),
                            "server": s.engine.now().timestamp_millis(),
                        });
                        if socket.send(Message::Text(pong.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
    if let Some(m) = module {
        let last = s
            .module_streams
            .lock()
            .map(|mut streams| {
                let n = streams.entry(m.clone()).or_default();
                *n = n.saturating_sub(1);
                *n == 0
            })
            .unwrap_or(false);
        if last {
            s.engine.unregister_module(&m);
        }
    }
}
