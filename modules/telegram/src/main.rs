//! Telegram bot module.
//!
//! Long-polls the Telegram Bot API, forwards messages to the engine and
//! delivers her replies with a typing indicator. Photos and voice messages
//! are uploaded to the engine, which describes and transcribes them. The
//! "/" menu of private chats lists the commands the engine answers. When
//! Telegram refuses to poll (another instance on the same token, a
//! webhook, a revoked token) the module reports it to the engine and
//! keeps retrying with a backoff.
//! Settings come from the engine (`bot_token`), so the token never sits in
//! this process's command line or environment.

mod telegram;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use oshi_core::event::{EngineEvent, EventEnvelope};
use oshi_core::message::{
    Attachment, AttachmentKind, ExternalChat, ExternalUser, InboundMessage, ReceiptStatus,
};
use oshi_core::module::capability;
use oshi_core::platform::{ChatKind, Platform};
use oshi_module_sdk::{ModuleClient, ModuleHealth, ModuleHello, reason};
use serde::Deserialize;
use tokio::sync::{Mutex, mpsc};

use crate::telegram::{Bot, FileRef, Message, Update};

#[derive(Debug, Deserialize)]
struct Settings {
    bot_token: String,
    /// Only these chat ids are served when set.
    #[serde(default)]
    allowed_chats: Vec<i64>,
    /// Sticker set names she can pick stickers from.
    #[serde(default)]
    sticker_sets: Vec<String>,
}

struct State {
    bot: Bot,
    client: ModuleClient,
    username: String,
    bot_id: i64,
    /// Sticker file ids by emoji.
    stickers: BTreeMap<String, Vec<String>>,
    /// One delivery queue per chat keeps bubbles in order.
    queues: Mutex<HashMap<i64, mpsc::UnboundedSender<Delivery>>>,
    /// Chats that already got the "private chat" notice.
    noticed: Mutex<HashSet<i64>>,
}

struct Delivery {
    text: String,
    attachments: Vec<Attachment>,
    typing_ms: u64,
    reply_to: Option<i64>,
    seed: u64,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let client = ModuleClient::from_env().context("this program is started by `oshi serve`")?;
    let settings: Settings = client
        .wait_for_settings(|s: &Settings| {
            let ready = !s.bot_token.trim().is_empty();
            if !ready {
                tracing::warn!(
                    "bot_token is empty; set it with `oshi module config telegram bot_token <token>`"
                );
            }
            ready
        })
        .await;
    let bot = Bot::new(&settings.bot_token)?;
    let me = bot
        .get_me()
        .await
        .context("Telegram rejected the bot token")?;
    tracing::info!(bot = %me.username.clone().unwrap_or_default(), "telegram bot ready");
    let stickers = load_stickers(&bot, &settings.sticker_sets).await;
    register_commands(&client, &bot).await;
    let state = Arc::new(State {
        bot,
        client: client.clone(),
        username: me.username.unwrap_or_default(),
        bot_id: me.id,
        stickers,
        queues: Mutex::new(HashMap::new()),
        noticed: Mutex::new(Default::default()),
    });

    let mut capabilities = vec![capability::PHOTOS.to_string()];
    if !state.stickers.is_empty() {
        capabilities.push(capability::STICKERS.to_string());
    }
    let hello = ModuleHello {
        module_id: client.module_id().to_string(),
        version: env!("CARGO_PKG_VERSION").into(),
        platforms: vec![Platform::new(Platform::TELEGRAM)],
        tools: Vec::new(),
        features: Vec::new(),
        capabilities,
        stickers: state.stickers.keys().cloned().collect(),
        // `/start <code>` from this link comes back as `/link <code>`.
        link_url: (!state.username.is_empty())
            .then(|| format!("https://t.me/{}?start={{code}}", state.username)),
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

/// Puts the engine's commands in the "/" menu of private chats. The engine
/// answers them itself; this only lists them.
async fn register_commands(client: &ModuleClient, bot: &Bot) {
    let commands = match client.commands().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "could not read the engine's commands");
            return;
        }
    };
    // Telegram takes 1-32 of a-z, 0-9 and _, and up to 256 characters of description.
    let menu: Vec<(String, String)> = commands
        .into_iter()
        .filter(|c| {
            (1..=32).contains(&c.command.len())
                && c.command
                    .chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
                && !c.description.trim().is_empty()
        })
        .map(|c| (c.command, c.description.chars().take(256).collect()))
        .collect();
    if menu.is_empty() {
        return;
    }
    match bot.set_my_commands(&menu).await {
        Ok(_) => tracing::info!(count = menu.len(), "command menu set"),
        Err(e) => tracing::warn!(error = %e, "could not set the command menu"),
    }
}

/// Static and animated stickers from the configured sets, by emoji.
async fn load_stickers(bot: &Bot, sets: &[String]) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in sets.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        match bot.get_sticker_set(name).await {
            Ok(set) => {
                for s in set.stickers {
                    if let Some(e) = s.emoji.filter(|e| !e.is_empty()) {
                        out.entry(e).or_default().push(s.file_id);
                    }
                }
                tracing::info!(set = %set.name, "sticker set loaded");
            }
            Err(e) => tracing::warn!(set = %name, error = %e, "could not load sticker set"),
        }
    }
    out
}

/// First wait after Telegram refused to poll; doubles up to `REFUSED_MAX_WAIT`.
const REFUSED_FIRST_WAIT: Duration = Duration::from_secs(10);
const REFUSED_MAX_WAIT: Duration = Duration::from_secs(120);
/// Two instances take turns, so a poll can work between two conflicts.
/// The conflict counts as over after this long without one; it must be
/// longer than two waits at the maximum.
const CONFLICT_OVER_AFTER: Duration = Duration::from_secs(300);

/// Why Telegram refuses to poll, since when it last did.
struct Refused {
    reason: &'static str,
    last: Instant,
}

/// Sends a health report; the SDK sends it again after a reconnect.
async fn report(client: &ModuleClient, health: ModuleHealth) {
    if let Err(e) = client.report_health(health).await {
        tracing::warn!(error = %e, "could not report health to the engine");
    }
}

async fn poll(client: &ModuleClient, state: &Arc<State>, allowed: &[i64]) {
    let mut offset: i64 = 0;
    let mut refused: Option<Refused> = None;
    let mut wait = REFUSED_FIRST_WAIT;
    loop {
        let updates = match state.bot.get_updates(offset, 50).await {
            Ok(u) => {
                let over = refused.as_ref().is_some_and(|r| {
                    r.reason != reason::TOKEN_CONFLICT || r.last.elapsed() >= CONFLICT_OVER_AFTER
                });
                if over {
                    tracing::info!("telegram accepts polling again");
                    refused = None;
                    wait = REFUSED_FIRST_WAIT;
                    report(client, ModuleHealth::ok()).await;
                }
                u
            }
            Err(e) => {
                let api = e.downcast_ref::<telegram::ApiError>();
                match api.and_then(|a| a.reason().map(|r| (r, a.description.clone()))) {
                    Some((why, detail)) => {
                        if refused.as_ref().is_none_or(|r| r.reason != why) {
                            tracing::warn!(reason = why, %detail, "telegram refuses getUpdates, retrying with backoff");
                            report(client, ModuleHealth::failing(why, detail)).await;
                        }
                        refused = Some(Refused {
                            reason: why,
                            last: Instant::now(),
                        });
                        tokio::time::sleep(wait).await;
                        wait = (wait * 2).min(REFUSED_MAX_WAIT);
                    }
                    None => {
                        tracing::warn!(error = %e, "getUpdates failed");
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                }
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

/// Downloads a file from Telegram and hands it to the engine. On failure
/// the attachment is still sent, without media, so she knows it was there.
async fn fetch(state: &State, file: &str, mime: &str, mut att: Attachment) -> Attachment {
    let res = async {
        let bytes = state.bot.download(file).await?;
        let info = state
            .client
            .upload_media(bytes, mime, att.name.as_deref())
            .await?;
        anyhow::Ok(info)
    }
    .await;
    match res {
        Ok(info) => {
            att.media_id = Some(info.id);
            att.mime = Some(info.mime);
        }
        Err(e) => tracing::warn!(error = %e, "could not pass a file to the engine"),
    }
    att
}

fn audio_attachment(f: &FileRef, default_mime: &str, name: &str) -> (String, Attachment) {
    let mime = f.mime_type.clone().unwrap_or_else(|| default_mime.into());
    let mut att = Attachment::new(AttachmentKind::Audio);
    att.name = Some(f.file_name.clone().unwrap_or_else(|| name.into()));
    if let Some(secs) = f.duration {
        att.description = Some(format!("{secs} s"));
    }
    (mime, att)
}

fn too_big(f: &FileRef) -> bool {
    f.file_size.is_some_and(|s| s > telegram::MAX_DOWNLOAD)
}

async fn attachments_of(state: &State, m: &Message) -> Vec<Attachment> {
    let mut out = Vec::new();
    if let Some(photo) = m.photo.as_ref().and_then(|sizes| {
        // Largest size under the download limit.
        sizes
            .iter()
            .filter(|p| p.file_size.is_none_or(|s| s <= telegram::MAX_DOWNLOAD))
            .max_by_key(|p| p.width * p.height)
    }) {
        let att = Attachment::new(AttachmentKind::Image);
        out.push(fetch(state, &photo.file_id, "image/jpeg", att).await);
    }
    for (f, mime, name) in [
        (&m.voice, "audio/ogg", "voice.ogg"),
        (&m.audio, "audio/mpeg", "audio.mp3"),
    ] {
        let Some(f) = f else { continue };
        let (mime, att) = audio_attachment(f, mime, name);
        if too_big(f) {
            out.push(att);
        } else {
            out.push(fetch(state, &f.file_id, &mime, att).await);
        }
    }
    if m.video.is_some() || m.video_note.is_some() {
        let mut att = Attachment::new(AttachmentKind::Video);
        att.description = Some("a video".into());
        out.push(att);
    }
    if let Some(d) = &m.document {
        let mime = d.mime_type.clone().unwrap_or_default();
        if mime.starts_with("image/") && !too_big(d) {
            let mut att = Attachment::new(AttachmentKind::Image);
            att.name = d.file_name.clone();
            out.push(fetch(state, &d.file_id, &mime, att).await);
        } else {
            let mut att = Attachment::new(AttachmentKind::File);
            att.name = d.file_name.clone();
            att.mime = d.mime_type.clone();
            out.push(att);
        }
    }
    if let Some(s) = &m.sticker {
        let mut att = Attachment::new(AttachmentKind::Sticker);
        att.name = s.emoji.clone();
        let emoji = s.emoji.clone().unwrap_or_default();
        att.description = Some(match &s.set_name {
            Some(set) => format!("a sticker {emoji} from the set {set}"),
            None => format!("a sticker {emoji}"),
        });
        out.push(att);
    }
    out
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
    // `t.me/<bot>?start=<code>` arrives as `/start <code>`: a link code.
    if let Some(code) = text.trim().strip_prefix("/start ") {
        text = format!("/link {}", code.trim());
    } else if text.trim() == "/start" {
        text = "(opened the chat)".into();
    }
    let attachments = attachments_of(state, &m).await;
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
    // Link questions and results are always shown; other notices once per chat.
    let is_link = receipt.answer || msg.text.starts_with("/link ");
    if let Some(notice) = receipt.notice
        && kind == ChatKind::Private
        && (is_link
            || (matches!(
                receipt.status,
                ReceiptStatus::Ignored | ReceiptStatus::Pending
            ) && state.noticed.lock().await.insert(m.chat.id)))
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
                attachments: message.attachments,
                typing_ms: message.typing_ms,
                reply_to: message.reply_to_external_id.and_then(|r| r.parse().ok()),
                seed: env.seq,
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

/// A sticker for this emoji, or for one that starts the same way
/// (emoji with and without a variation selector).
fn pick_sticker<'a>(state: &'a State, emoji: &str, seed: u64) -> Option<&'a str> {
    let base: String = emoji.chars().filter(|c| *c != '\u{fe0f}').collect();
    let list = state.stickers.get(emoji).or_else(|| {
        state
            .stickers
            .iter()
            .find(|(k, _)| k.chars().filter(|c| *c != '\u{fe0f}').collect::<String>() == base)
            .map(|(_, v)| v)
    })?;
    list.get(seed as usize % list.len().max(1))
        .map(String::as_str)
}

async fn deliver(state: &State, chat: i64, d: Delivery) -> anyhow::Result<()> {
    let photo = d
        .attachments
        .iter()
        .find(|a| a.kind == AttachmentKind::Image && a.media_id.is_some());
    let mut reply_to = d.reply_to;
    let mut text_sent = d.text.trim().is_empty();
    if let Some(p) = photo
        && let Some(id) = &p.media_id
    {
        let (bytes, mime) = state.client.download_media(id).await?;
        // Captions are limited to 1024 characters; longer text goes first.
        let caption = (d.text.chars().count() <= 1024 && !text_sent).then_some(d.text.as_str());
        if caption.is_none() && !text_sent {
            state.bot.send_message(chat, &d.text, reply_to).await?;
            reply_to = None;
        }
        state
            .bot
            .send_photo(chat, bytes, &mime, caption, reply_to)
            .await?;
        reply_to = None;
        text_sent = true;
    }
    if !text_sent {
        state.bot.send_message(chat, &d.text, reply_to).await?;
        reply_to = None;
    }
    for s in d
        .attachments
        .iter()
        .filter(|a| a.kind == AttachmentKind::Sticker)
    {
        let emoji = s.name.clone().unwrap_or_default();
        match pick_sticker(state, &emoji, d.seed) {
            Some(file) => {
                state.bot.send_sticker(chat, file, reply_to).await?;
            }
            None if !emoji.is_empty() => {
                state.bot.send_message(chat, &emoji, reply_to).await?;
            }
            None => {}
        }
        reply_to = None;
    }
    Ok(())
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
            let action = if d
                .attachments
                .iter()
                .any(|a| a.kind == AttachmentKind::Image)
            {
                "upload_photo"
            } else {
                "typing"
            };
            // Telegram shows the action for about 5 seconds per call.
            let mut left = d.typing_ms.min(12_000);
            while left > 0 {
                let _ = state2.bot.send_chat_action(chat, action).await;
                let step = left.min(4_500);
                tokio::time::sleep(Duration::from_millis(step)).await;
                left -= step;
            }
            if let Err(e) = deliver(&state2, chat, d).await {
                tracing::warn!(chat, error = %e, "delivery failed");
            }
        }
    });
    queues.insert(chat, tx.clone());
    tx
}
