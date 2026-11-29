//! Telegram bot module.
//!
//! Long-polls the Telegram Bot API, forwards messages to the engine and
//! delivers her replies with a typing indicator. Settings come from the
//! engine (`bot_token`), so the token never sits in this process's
//! command line or environment.

mod telegram;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use oshi_core::event::{EngineEvent, EventEnvelope};
use oshi_core::message::{ExternalChat, ExternalUser, InboundMessage, ReceiptStatus};
use oshi_core::platform::{ChatKind, Platform};
use oshi_module_sdk::{ModuleClient, ModuleHello};
use serde::Deserialize;
use tokio::sync::{Mutex, mpsc};

use crate::telegram::{Bot, Update};

#[derive(Debug, Deserialize)]
struct Settings {
    bot_token: String,
    /// Only these chat ids are served when set.
    #[serde(default)]
    allowed_chats: Vec<i64>,
}

struct State {
    bot: Bot,
    username: String,
    bot_id: i64,
    /// One delivery queue per chat keeps bubbles in order.
    queues: Mutex<HashMap<i64, mpsc::UnboundedSender<Delivery>>>,
    /// Chats that already got the "private chat" notice.
    noticed: Mutex<std::collections::HashSet<i64>>,
}

struct Delivery {
    text: String,
    typing_ms: u64,
    reply_to: Option<i64>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let client = ModuleClient::from_env().context("this program is started by `oshi serve`")?;
    let settings: Settings = wait_for_settings(&client).await;
    let bot = Bot::new(&settings.bot_token)?;
    let me = bot
        .get_me()
        .await
        .context("Telegram rejected the bot token")?;
    tracing::info!(bot = %me.username.clone().unwrap_or_default(), "telegram bot ready");
    let state = Arc::new(State {
        bot,
        username: me.username.unwrap_or_default(),
        bot_id: me.id,
        queues: Mutex::new(HashMap::new()),
        noticed: Mutex::new(Default::default()),
    });

    let hello = ModuleHello {
        module_id: client.module_id().to_string(),
        version: env!("CARGO_PKG_VERSION").into(),
        platforms: vec![Platform::new(Platform::TELEGRAM)],
        tools: Vec::new(),
        features: Vec::new(),
    };
    let events = {
        let client = client.clone();
        let state = state.clone();
        tokio::spawn(async move {
            client
                .run(hello, move |env| {
                    let state = state.clone();
                    async move { on_event(&state, env).await }
                })
                .await
        })
    };
    poll(&client, &state, &settings.allowed_chats).await;
    events.abort();
    Ok(())
}

async fn wait_for_settings(client: &ModuleClient) -> Settings {
    let mut delay = Duration::from_secs(2);
    loop {
        match client.settings::<Settings>().await {
            Ok(s) if !s.bot_token.trim().is_empty() => return s,
            Ok(_) => tracing::warn!(
                "bot_token is empty; set it with `oshi module config telegram bot_token <token>`"
            ),
            Err(e) => tracing::warn!(error = %e, "waiting for settings"),
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(60));
    }
}

async fn poll(client: &ModuleClient, state: &Arc<State>, allowed: &[i64]) {
    let mut offset: i64 = 0;
    loop {
        let updates = match state.bot.get_updates(offset, 50).await {
            Ok(u) => u,
            Err(e) => {
                tracing::warn!(error = %e, "getUpdates failed");
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        for u in updates {
            offset = offset.max(u.update_id + 1);
            if let Err(e) = handle_update(client, state, allowed, u).await {
                tracing::warn!(error = %e, "could not forward message");
            }
        }
    }
}

async fn handle_update(
    client: &ModuleClient,
    state: &Arc<State>,
    allowed: &[i64],
    u: Update,
) -> anyhow::Result<()> {
    let Some(m) = u.message else { return Ok(()) };
    if !allowed.is_empty() && !allowed.contains(&m.chat.id) {
        return Ok(());
    }
    let Some(from) = m.from.as_ref() else {
        return Ok(());
    };
    if from.is_bot {
        return Ok(());
    }
    let mut text = m.text.clone().or(m.caption.clone()).unwrap_or_default();
    let mut attachments = Vec::new();
    if m.photo.as_ref().is_some_and(|p| !p.is_empty()) {
        attachments.push(oshi_core::message::Attachment {
            kind: oshi_core::message::AttachmentKind::Image,
            url: None,
            mime: None,
            name: None,
            description: Some("a photo".into()),
        });
    }
    if let Some(s) = &m.sticker {
        attachments.push(oshi_core::message::Attachment {
            kind: oshi_core::message::AttachmentKind::Sticker,
            url: None,
            mime: None,
            name: None,
            description: Some(format!("a sticker {}", s.emoji.clone().unwrap_or_default())),
        });
    }
    if text.trim() == "/start" {
        text = "(opened the chat)".into();
    }
    if text.trim().is_empty() && attachments.is_empty() {
        return Ok(());
    }
    let kind = match m.chat.kind.as_str() {
        "private" => ChatKind::Private,
        "channel" => ChatKind::Channel,
        _ => ChatKind::Group,
    };
    let mention = format!("@{}", state.username).to_lowercase();
    let replied_to_bot = m
        .reply_to_message
        .as_ref()
        .and_then(|r| r.from.as_ref())
        .is_some_and(|f| f.id == state.bot_id);
    let addressed =
        kind == ChatKind::Private || text.to_lowercase().contains(&mention) || replied_to_bot;
    let display = [
        from.first_name.clone(),
        from.last_name.clone().unwrap_or_default(),
    ]
    .join(" ")
    .trim()
    .to_string();
    let msg = InboundMessage {
        platform: Platform::new(Platform::TELEGRAM),
        chat: ExternalChat {
            id: m.chat.id.to_string(),
            kind,
            title: m.chat.title.clone(),
        },
        sender: ExternalUser {
            id: from.id.to_string(),
            display_name: Some(display),
            username: from.username.clone(),
        },
        text,
        attachments,
        external_id: Some(m.message_id.to_string()),
        reply_to_external_id: m
            .reply_to_message
            .as_ref()
            .map(|r| r.message_id.to_string()),
        sent_at: chrono_from_unix(m.date),
        addressed,
    };
    let receipt = client.send(&msg).await?;
    if matches!(
        receipt.status,
        ReceiptStatus::Ignored | ReceiptStatus::Pending
    ) && kind == ChatKind::Private
        && let Some(notice) = receipt.notice
        && state.noticed.lock().await.insert(m.chat.id)
    {
        state.bot.send_message(m.chat.id, &notice, None).await?;
    }
    Ok(())
}

fn chrono_from_unix(secs: i64) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::from_timestamp(secs, 0)
}

async fn on_event(state: &Arc<State>, env: EventEnvelope) {
    match env.event {
        EngineEvent::MessageOutbound { message, .. }
            if message.platform.as_str() == Platform::TELEGRAM =>
        {
            let Ok(chat) = message.external_chat_id.parse::<i64>() else {
                return;
            };
            let delivery = Delivery {
                text: message.text,
                typing_ms: message.typing_ms,
                reply_to: message.reply_to_external_id.and_then(|r| r.parse().ok()),
            };
            queue_for(state, chat).await.send(delivery).ok();
        }
        EngineEvent::Typing {
            platform,
            external_chat_id,
            active: true,
        } if platform.as_str() == Platform::TELEGRAM => {
            if let Ok(chat) = external_chat_id.parse::<i64>() {
                let _ = state.bot.send_chat_action(chat, "typing").await;
            }
        }
        _ => {}
    }
}

async fn queue_for(state: &Arc<State>, chat: i64) -> mpsc::UnboundedSender<Delivery> {
    let mut queues = state.queues.lock().await;
    if let Some(q) = queues.get(&chat)
        && !q.is_closed()
    {
        return q.clone();
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<Delivery>();
    let state2 = state.clone();
    tokio::spawn(async move {
        while let Some(d) = rx.recv().await {
            // Telegram shows "typing" for about 5 seconds per call.
            let mut left = d.typing_ms.min(12_000);
            while left > 0 {
                let _ = state2.bot.send_chat_action(chat, "typing").await;
                let step = left.min(4_500);
                tokio::time::sleep(Duration::from_millis(step)).await;
                left -= step;
            }
            if let Err(e) = state2.bot.send_message(chat, &d.text, d.reply_to).await {
                tracing::warn!(chat, error = %e, "sendMessage failed");
            }
        }
    });
    queues.insert(chat, tx.clone());
    tx
}
