//! Inbound pipeline: a module (or a user client) hands over a platform
//! message; the engine resolves the sender, stores the message and
//! schedules a reply according to presence and preference. Photos and
//! voice messages are read in a task first; the reply waits for them.

use oshi_core::config::UnknownUserPolicy;
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::feature;
use oshi_core::ids::{ChatId, MessageId, UserId};
use oshi_core::message::{InboundMessage, Origin, Receipt, ReceiptStatus, Role, StoredMessage};
use oshi_core::platform::{ChatKind, Platform};
use oshi_core::rng::stable_hash;
use oshi_core::user::{Identity, User, UserRole};
use oshi_core::{Error, Result};
use oshi_store::{chats, users};

use crate::Engine;
use crate::media::{PendingAttachments, attachments_meta, render_content};
use crate::novel::is_novel;
use crate::scheduler::{Job, JobKind};

/// Who handed the message to the engine.
#[derive(Debug, Clone)]
pub enum Sender {
    /// A platform module; the platform user is resolved through identities.
    Module(String),
    /// A client bound to one user (web chat, terminal). The sender id in the
    /// message is replaced by this user.
    User(UserId),
    /// Admin tooling; resolved through identities like a module.
    Admin,
}

/// Longest message taken in; each one goes to the model whole.
pub const MAX_INBOUND_CHARS: usize = 8000;

fn ignored(notice: Option<String>) -> Receipt {
    Receipt {
        status: ReceiptStatus::Ignored,
        chat_id: None,
        message_id: None,
        user_id: None,
        notice,
        answer: false,
    }
}

impl Engine {
    pub async fn receive(&self, sender: Sender, mut msg: InboundMessage) -> Result<Receipt> {
        if msg.text.trim().is_empty() && msg.attachments.is_empty() {
            return Err(Error::invalid("empty message"));
        }
        if msg.text.chars().count() > MAX_INBOUND_CHARS {
            return Err(Error::invalid(format!(
                "message is longer than {MAX_INBOUND_CHARS} characters"
            )));
        }
        let novel = is_novel(&msg.platform);
        if novel {
            // Novel chats are in person: one private chat per signed-in user.
            let Sender::User(uid) = &sender else {
                return Err(Error::invalid(
                    "novel messages come from a client signed in as a user",
                ));
            };
            msg.chat.id = uid.to_string();
            msg.chat.kind = ChatKind::Private;
            msg.chat.title = None;
            msg.addressed = true;
        } else if let Sender::User(uid) = &sender {
            // A user key never speaks for anyone else: not on a platform a
            // module serves (someone's Telegram chat), and only in its own
            // private chat everywhere else.
            if !self.is_client_platform(&msg.platform)
                && self
                    .modules()
                    .iter()
                    .any(|m| m.hello.platforms.contains(&msg.platform))
            {
                return Err(Error::forbidden(format!(
                    "a module serves `{}`; user keys post only in their own chat of a client",
                    msg.platform
                )));
            }
            // Web chat and other browser parts: one private chat per user,
            // whatever the client sent.
            msg.chat.id = uid.to_string();
            msg.chat.kind = ChatKind::Private;
            msg.chat.title = None;
            msg.addressed = true;
            // Files only of the kinds an installed extension turns on.
            let caps = self.platform_caps(&msg.platform);
            msg.attachments.retain(|a| match a.kind {
                oshi_core::message::AttachmentKind::Image => {
                    caps.has(oshi_core::module::capability::PHOTOS)
                }
                oshi_core::message::AttachmentKind::Audio => {
                    caps.has(oshi_core::module::capability::AUDIO_IN)
                }
                oshi_core::message::AttachmentKind::Sticker => {
                    a.media_id.is_none()
                        && a.name.as_ref().is_some_and(|e| caps.stickers.contains(e))
                }
                _ => false,
            });
            if msg.text.trim().is_empty() && msg.attachments.is_empty() {
                return Err(Error::invalid("this chat does not take that kind of file"));
            }
        }
        if msg.chat.id.trim().is_empty() {
            return Err(Error::invalid("chat.id is required"));
        }
        if !matches!(sender, Sender::User(_)) && msg.sender.id.trim().is_empty() {
            return Err(Error::invalid("sender.id is required"));
        }
        // `/help` and `/link <code>` from a platform account, and the answer
        // to the link question; none of them is stored. `/help` comes first
        // so an open link question stays open.
        if !matches!(sender, Sender::User(_)) {
            if crate::commands::is_help(&msg.text) {
                return self.help(&msg).await;
            }
            if let Some(code) = crate::link::parse_link_command(&msg.text) {
                return self.link_with_code(&msg, &code).await;
            }
            if let Some(answer) = self.link_answer(&msg).await {
                return answer;
            }
        }
        let now = self.now();
        let cfg = self.config();
        let i18n = oshi_i18n::global();

        // 1. who is this
        let user = match &sender {
            Sender::User(id) => {
                let id = *id;
                let u = self
                    .inner
                    .db
                    .call(move |c| users::get(c, &id))
                    .await?
                    .ok_or_else(|| Error::not_found("user bound to this key no longer exists"))?;
                Some(u)
            }
            Sender::Module(_) | Sender::Admin => {
                let platform = msg.platform.clone();
                let ext = msg.sender.id.clone();
                self.inner
                    .db
                    .call(move |c| users::find_by_identity(c, &platform, &ext))
                    .await?
            }
        };
        let user = match user {
            Some(u) => u,
            None => match cfg.users.unknown_users {
                UnknownUserPolicy::Ignore => {
                    return Ok(ignored(Some(i18n.t(None, "engine-unknown-user"))));
                }
                UnknownUserPolicy::Pending | UnknownUserPolicy::Guest => {
                    let pending = cfg.users.unknown_users == UnknownUserPolicy::Pending;
                    let u = User {
                        id: UserId::new(),
                        display_name: oshi_core::text::clean_name(
                            &msg.sender
                                .display_name
                                .clone()
                                .or_else(|| msg.sender.username.clone())
                                .unwrap_or_else(|| format!("{} {}", msg.platform, msg.sender.id)),
                        ),
                        role: UserRole::Guest,
                        locale: cfg.locale.default.clone(),
                        timezone: None,
                        enabled: !pending,
                        created_at: now,
                        features: Default::default(),
                    };
                    let ident = Identity {
                        platform: msg.platform.clone(),
                        external_id: msg.sender.id.clone(),
                        user_id: u.id,
                        display_name: msg.sender.display_name.clone(),
                        username: msg.sender.username.clone(),
                    };
                    let stored = u.clone();
                    self.inner
                        .db
                        .call(move |c| {
                            users::create(c, &stored)?;
                            users::link_identity(c, &ident)
                        })
                        .await?;
                    if pending {
                        self.inner.bus.publish(
                            Audience::Admin,
                            EngineEvent::ModuleStatus {
                                module_id: "users".into(),
                                status: "pending_user".into(),
                                detail: Some(format!("{} ({})", u.display_name, u.id)),
                            },
                        );
                        return Ok(Receipt {
                            status: ReceiptStatus::Pending,
                            chat_id: None,
                            message_id: None,
                            user_id: Some(u.id),
                            notice: Some(i18n.t(Some(&u.locale), "engine-pending-user")),
                            answer: false,
                        });
                    }
                    u
                }
            },
        };
        if !user.enabled {
            return Ok(ignored(None));
        }
        if !self.feature_enabled(&user, feature::CHAT)
            || (novel && !self.feature_enabled(&user, feature::NOVEL))
        {
            return Ok(ignored(Some(
                i18n.t(Some(&user.locale), "engine-feature-disabled"),
            )));
        }

        // 2. chat and message log
        let platform = msg.platform.clone();
        let ext_chat = msg.chat.id.clone();
        let kind = msg.chat.kind;
        let title = msg.chat.title.clone();
        let uid = user.id;
        let chat = self
            .inner
            .db
            .call(move |c| {
                chats::get_or_create(
                    c,
                    &platform,
                    &ext_chat,
                    kind,
                    title.as_deref(),
                    Some(uid),
                    now,
                )
            })
            .await?;
        if let Some(ext) = msg.external_id.clone() {
            let chat_id = chat.id;
            if self
                .inner
                .db
                .call(move |c| chats::has_external(c, &chat_id, &ext))
                .await?
            {
                return Ok(Receipt {
                    status: ReceiptStatus::Duplicate,
                    chat_id: Some(chat.id),
                    message_id: None,
                    user_id: Some(user.id),
                    notice: None,
                    answer: false,
                });
            }
        }
        let attachments = self.usable_attachments(&sender, &msg.attachments).await;
        let content = render_content(&msg.text, &attachments, &[]);
        let mut meta = serde_json::json!({
            "sender": msg.sender.display_name.clone().or(msg.sender.username.clone()),
            "reply_to": msg.reply_to_external_id,
        });
        if !attachments.is_empty() {
            meta["attachments"] = attachments_meta(&attachments, &[]);
        }
        // Typed on a phone while standing in front of her in novel mode.
        if !novel && kind == ChatKind::Private && self.in_front(user.id).await {
            meta["in_front"] = true.into();
        }
        let stored = StoredMessage {
            id: MessageId::new(),
            chat_id: chat.id,
            user_id: Some(user.id),
            role: Role::User,
            origin: Origin::Platform,
            platform: msg.platform.clone(),
            content,
            // Clients signed in as a user cannot backdate their messages.
            created_at: match sender {
                Sender::User(_) => now,
                _ => msg.sent_at.unwrap_or(now).min(now),
            },
            external_id: msg.external_id.clone(),
            meta: meta.clone(),
        };
        let row = stored.clone();
        self.inner
            .db
            .call(move |c| chats::insert_message(c, &row))
            .await?;
        self.claim_media(&attachments, user.id, chat.id).await;
        self.note_activity(user.id, &msg.platform, stored.created_at)
            .await;
        if is_novel(&msg.platform) {
            self.novel_spoke(user.id).await;
        }
        let mut accepted = Receipt {
            status: ReceiptStatus::Accepted,
            chat_id: Some(chat.id),
            message_id: Some(stored.id),
            user_id: Some(user.id),
            notice: None,
            answer: false,
        };

        // 3. group chats: only answer when addressed
        let addressed = chat.kind == ChatKind::Private || msg.addressed;
        if let Some(d) = self.inner.debug.log.when_on() {
            d.record(
                oshi_core::debug::kind::INBOUND,
                Some(user.id),
                Some(chat.id),
                format!(
                    "{} on {}: {} chars{}{}",
                    user.display_name,
                    msg.platform,
                    msg.text.chars().count(),
                    if attachments.is_empty() {
                        String::new()
                    } else {
                        format!(", {} attachments", attachments.len())
                    },
                    if addressed { "" } else { ", not addressed" }
                ),
                serde_json::json!({
                    "message_id": stored.id,
                    "platform": msg.platform,
                    "chat_kind": chat.kind,
                    "addressed": addressed,
                    "attachments": attachments.len(),
                    "external_id": msg.external_id,
                    "sent_at": msg.sent_at,
                    "in_front": meta.get("in_front").is_some(),
                }),
            );
        }
        if !addressed {
            return Ok(accepted);
        }

        // Novel mode: she hears it only when she is here and awake. What is
        // said meanwhile gets an answer when they meet.
        let mut reply = true;
        if novel {
            self.novel_touch(chat.id, now);
            // Where she is may have changed since the last life tick.
            self.novel_sync().await?;
            let here = self.colocated(uid).await?;
            let asleep = here && self.her_asleep(now);
            if !here || asleep {
                reply = false;
                let name = cfg.character.name.clone();
                // Still on the way somewhere: say where to.
                let going = match self.user_trip(uid).await? {
                    Some(t) if !here => self.scene(&t.to).map(|s| s.name),
                    _ => None,
                };
                accepted.notice = Some(match going {
                    Some(place) => i18n.t_args(
                        Some(&user.locale),
                        "engine-novel-on-the-way",
                        &[("name", name.as_str()), ("place", place.as_str())],
                    ),
                    None => {
                        let key = if asleep {
                            "engine-novel-asleep"
                        } else {
                            "engine-novel-not-here"
                        };
                        i18n.t_args(Some(&user.locale), key, &[("name", name.as_str())])
                    }
                });
            }
        }

        // 4. photos and voice messages are read first; the reply waits
        if self.feature_enabled(&user, feature::ATTACHMENTS) && self.needs_perception(&attachments)
        {
            self.begin_attachments(chat.id);
            let engine = self.clone();
            let job = PendingAttachments {
                message_id: stored.id,
                chat_id: chat.id,
                user_id: user.id,
                platform: msg.platform.clone(),
                text: msg.text.clone(),
                attachments,
                meta,
                reply,
            };
            let scope = self.debug_scope(Some(user.id), Some(chat.id), "attachments");
            tokio::spawn(oshi_core::debug::scoped(scope, async move {
                engine.finish_attachments(job).await
            }));
            return Ok(accepted);
        }
        if !reply || self.attachments_pending(&chat.id) {
            // An earlier photo is still being looked at; its task schedules the reply.
            return Ok(accepted);
        }

        // 5. schedule a reply
        self.schedule_reply(chat.id, uid, &msg.platform, stored.id)
            .await?;
        Ok(accepted)
    }

    /// Queues a reply to a chat with a delay from her day and mood.
    pub(crate) async fn schedule_reply(
        &self,
        chat_id: ChatId,
        uid: UserId,
        platform: &Platform,
        message_id: MessageId,
    ) -> Result<()> {
        let now = self.now();
        let rel = self
            .inner
            .db
            .call(move |c| users::relationship(c, &uid))
            .await?;
        let roll = (stable_hash(&[message_id.to_string().as_bytes()]) % 10_000) as f64 / 10_000.0;
        if is_novel(platform) {
            // Face to face: a moment to take it in, then she answers.
            let ms = 800.0 + roll * 2200.0;
            self.queue_for(
                Some(uid),
                Job {
                    chat_id: Some(chat_id),
                    platform: Some(platform.clone()),
                    kind: JobKind::Reply,
                    priority: rel.preference() + 1.0,
                    created_at: now,
                    not_before: now + chrono::Duration::milliseconds(ms as i64),
                    on_presence: false,
                },
                "face to face in novel mode",
                || serde_json::json!({ "roll": roll, "relationship": rel }),
            );
            return Ok(());
        }
        if self.window(platform).is_some() || self.in_front(uid).await {
            // She is at the phone, or saw them type it standing in front
            // of her: only the moment it takes to read it.
            let ms = 1000.0 + roll * 2000.0;
            let window = self.window(platform);
            self.queue_for(
                Some(uid),
                Job {
                    chat_id: Some(chat_id),
                    platform: Some(platform.clone()),
                    kind: JobKind::Reply,
                    priority: rel.preference(),
                    created_at: now,
                    not_before: now + chrono::Duration::milliseconds(ms as i64),
                    on_presence: false,
                },
                if window.is_some() {
                    "she is at the phone"
                } else {
                    "they are standing in front of her"
                },
                || serde_json::json!({ "roll": roll, "window": window, "relationship": rel }),
            );
            return Ok(());
        }
        let online = self.is_online(platform);
        let delay = self
            .life()
            .reply_delay(now, &rel, &self.emotion(), online, roll);
        let busy_in_session = self
            .inner
            .sessions
            .lock()
            .map(|s| s.contains_key(&chat_id))
            .unwrap_or(false);
        let delay = if busy_in_session && online {
            // already talking: answer at chat speed
            delay.min(chrono::Duration::seconds(20))
        } else {
            delay
        };
        let job = Job {
            chat_id: Some(chat_id),
            platform: Some(platform.clone()),
            kind: JobKind::Reply,
            priority: rel.preference(),
            created_at: now,
            not_before: now + delay,
            on_presence: !online,
        };
        self.queue_for(
            Some(uid),
            job,
            if online {
                "she is online"
            } else {
                "she is offline and reads it when she next looks"
            },
            || {
                serde_json::json!({
                    "online": online,
                    "roll": roll,
                    "delay_seconds": delay.num_seconds(),
                    "chat_speed": busy_in_session && online,
                    "block": self.life().block_at(now),
                    "mood": self.emotion().describe(),
                    "relationship": rel,
                })
            },
        );
        Ok(())
    }
}
