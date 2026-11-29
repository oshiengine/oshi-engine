//! Inbound pipeline: a module (or a user client) hands over a platform
//! message; the engine resolves the sender, stores the message and
//! schedules a reply according to presence and preference.

use oshi_core::config::UnknownUserPolicy;
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::feature;
use oshi_core::ids::{MessageId, UserId};
use oshi_core::message::{InboundMessage, Origin, Receipt, ReceiptStatus, Role, StoredMessage};
use oshi_core::platform::ChatKind;
use oshi_core::rng::stable_hash;
use oshi_core::user::{Identity, User, UserRole};
use oshi_core::{Error, Result};
use oshi_store::{chats, users};

use crate::Engine;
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

fn ignored(notice: Option<String>) -> Receipt {
    Receipt {
        status: ReceiptStatus::Ignored,
        chat_id: None,
        message_id: None,
        user_id: None,
        notice,
    }
}

impl Engine {
    pub async fn receive(&self, sender: Sender, msg: InboundMessage) -> Result<Receipt> {
        if msg.text.trim().is_empty() && msg.attachments.is_empty() {
            return Err(Error::invalid("empty message"));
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
                        display_name: msg
                            .sender
                            .display_name
                            .clone()
                            .or_else(|| msg.sender.username.clone())
                            .unwrap_or_else(|| format!("{} {}", msg.platform, msg.sender.id)),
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
                        });
                    }
                    u
                }
            },
        };
        if !user.enabled {
            return Ok(ignored(None));
        }
        if !self.feature_enabled(&user, feature::CHAT) {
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
                });
            }
        }
        let mut content = msg.text.trim().to_string();
        for a in &msg.attachments {
            let what = a
                .description
                .clone()
                .or_else(|| a.name.clone())
                .unwrap_or_else(|| format!("{:?}", a.kind).to_lowercase());
            content.push_str(&format!("\n[attachment: {what}]"));
        }
        let stored = StoredMessage {
            id: MessageId::new(),
            chat_id: chat.id,
            user_id: Some(user.id),
            role: Role::User,
            origin: Origin::Platform,
            platform: msg.platform.clone(),
            content,
            created_at: msg.sent_at.unwrap_or(now).min(now),
            external_id: msg.external_id.clone(),
            meta: serde_json::json!({
                "sender": msg.sender.display_name.clone().or(msg.sender.username.clone()),
                "reply_to": msg.reply_to_external_id,
            }),
        };
        let row = stored.clone();
        self.inner
            .db
            .call(move |c| chats::insert_message(c, &row))
            .await?;

        // 3. group chats: only answer when addressed
        if chat.kind != ChatKind::Private && !msg.addressed {
            return Ok(Receipt {
                status: ReceiptStatus::Accepted,
                chat_id: Some(chat.id),
                message_id: Some(stored.id),
                user_id: Some(user.id),
                notice: None,
            });
        }

        // 4. schedule a reply
        let rel = self
            .inner
            .db
            .call(move |c| users::relationship(c, &uid))
            .await?;
        let online = self.is_online(&msg.platform);
        let roll = (stable_hash(&[stored.id.to_string().as_bytes()]) % 10_000) as f64 / 10_000.0;
        let delay = self
            .life()
            .reply_delay(now, &rel, &self.emotion(), online, roll);
        let busy_in_session = self
            .inner
            .sessions
            .lock()
            .map(|s| s.contains_key(&chat.id))
            .unwrap_or(false);
        let delay = if busy_in_session && online {
            // already talking: answer at chat speed
            delay.min(chrono::Duration::seconds(20))
        } else {
            delay
        };
        self.inner.scheduler.push(Job {
            chat_id: Some(chat.id),
            platform: Some(msg.platform.clone()),
            kind: JobKind::Reply,
            priority: rel.preference(),
            created_at: now,
            not_before: now + delay,
            on_presence: !online,
        });
        Ok(Receipt {
            status: ReceiptStatus::Accepted,
            chat_id: Some(chat.id),
            message_id: Some(stored.id),
            user_id: Some(user.id),
            notice: None,
        })
    }
}
