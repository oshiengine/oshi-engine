//! Reply worker and turn execution.
//!
//! A turn: sync the chat session, run the stance pass, recall memories,
//! build the prompt, stream the reply under the watcher, run tools, then
//! deliver the reply and queue background upkeep. Only one turn runs at a
//! time, so she never answers two people at once and a reply is never cut
//! off by presence changes: the life tick waits for the turn to finish.

use chrono::{DateTime, Duration, Utc};
use futures::StreamExt;
use oshi_core::emotion::Relationship;
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::feature;
use oshi_core::ids::{ChatId, MessageId, UserId};
use oshi_core::message::{Attachment, Origin, OutboundMessage, Role, StoredMessage};
use oshi_core::platform::{ChatKind, Platform};
use oshi_core::rng::stable_hash;
use oshi_core::text::{estimate_tokens, truncate_chars};
use oshi_core::tool::{ToolCall, ToolOwner, ToolResult, ToolSpec};
use oshi_core::user::User;
use oshi_core::{Error, Result};
use oshi_life::{InitiativeReason, PickUp};
use oshi_llm::{ChatMessage, ChatRole, FinishReason, ModelHandle, StreamEvent};
use oshi_store::chats::{self, Chat};
use oshi_store::users;
use oshi_watcher::{Incident, IncidentKind, Recovery, ToolVerdict};

use crate::background::BackgroundJob;
use crate::prompt::{self, PromptInput, human_gap};
use crate::scheduler::{Job, JobKind};
use crate::session::{ChatSession, GoodbyeState};
use crate::window::{CheckBack, Window};
use crate::{Engine, stance_pass, tools};

/// Tool rounds allowed in one turn before a plain reply is forced.
const MAX_TOOL_ROUNDS: usize = 5;
/// Unread messages read on activation at most.
const MAX_UNREAD: usize = 30;

pub(crate) async fn worker(engine: Engine) {
    let mut shutdown = engine.shutdown_rx();
    loop {
        if *shutdown.borrow() {
            break;
        }
        let now = engine.now();
        let job = engine
            .inner
            .scheduler
            .take_ready(now, &|p: &Platform| engine.is_online(p));
        match job {
            Some(job) => {
                engine.inner.scheduler.set_busy(true);
                let label = format!("{:?}", job.kind);
                let (chat, name) = (job.chat_id, job.kind_name());
                let debug = engine.debug_log();
                let user = match debug.is_on() {
                    true => engine.job_user(&job).await,
                    false => job.user(),
                };
                let started = std::time::Instant::now();
                if let Some(d) = debug.when_on() {
                    let waited = (now - job.created_at).num_milliseconds().max(0) as f64 / 1000.0;
                    d.record(
                        oshi_core::debug::kind::STARTED,
                        user,
                        chat,
                        format!("{name} started after {waited:.1} s"),
                        job.debug_json(now),
                    );
                }
                let scope = engine.debug_scope(user, chat, name);
                // Its own task, so a panic ends this job and not the worker.
                let e = engine.clone();
                let out = tokio::spawn(oshi_core::debug::scoped(scope, async move {
                    run_job(&e, job).await
                }))
                .await;
                let outcome = match &out {
                    Ok(Ok(())) => "done".to_string(),
                    Ok(Err(e)) => format!("failed: {e}"),
                    Err(e) => format!("panicked: {e}"),
                };
                match out {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => tracing::error!(job = %label, error = %e, "turn failed"),
                    Err(e) => tracing::error!(job = %label, error = %e, "turn panicked"),
                }
                if let Some(d) = debug.when_on() {
                    let took = started.elapsed().as_secs_f64();
                    d.record(
                        oshi_core::debug::kind::FINISHED,
                        user,
                        chat,
                        format!("{name} {outcome} in {took:.1} s"),
                        serde_json::json!({ "kind": name, "outcome": outcome, "seconds": took }),
                    );
                }
                engine.inner.scheduler.set_busy(false);
            }
            None => {
                let wait = engine
                    .inner
                    .scheduler
                    .next_due()
                    .map(|t| (t - now).to_std().unwrap_or_default())
                    .unwrap_or(std::time::Duration::from_secs(5))
                    .min(std::time::Duration::from_secs(5));
                tokio::select! {
                    _ = engine.inner.scheduler.notified() => {}
                    _ = tokio::time::sleep(wait) => {}
                    _ = shutdown.changed() => {}
                }
            }
        }
    }
}

/// What kind of turn this is; decides the closing instruction.
#[derive(Debug, Clone)]
pub(crate) enum Situation {
    Reply,
    Initiative {
        user_id: UserId,
        reason: InitiativeReason,
        channels: String,
        preferred: String,
    },
    Goodbye {
        reason: String,
        back: String,
    },
    /// Writing back as promised after saying she was busy at `said_at`.
    CheckBack {
        said_at: DateTime<Utc>,
        from: Option<DateTime<Utc>>,
    },
}

/// In a novel chat she answers only while she is with the user and awake.
/// Messages left meanwhile get their reply when they meet.
async fn novel_away(engine: &Engine, chat_id: ChatId) -> Result<bool> {
    let chat = load_chat(engine, chat_id).await?;
    if !crate::novel::is_novel(&chat.platform) {
        return Ok(false);
    }
    let Some(uid) = chat.user_id else {
        return Ok(true);
    };
    Ok(!engine.colocated(uid).await? || engine.her_asleep(engine.now()))
}

async fn run_job(engine: &Engine, job: Job) -> Result<()> {
    match job.kind {
        JobKind::Reply => {
            let chat_id = job
                .chat_id
                .ok_or_else(|| Error::internal("reply job without chat"))?;
            // A photo is still being looked at; that task queues the reply.
            if engine.attachments_pending(&chat_id) {
                return Ok(());
            }
            if novel_away(engine, chat_id).await? {
                return Ok(());
            }
            run_turn(engine, chat_id, Situation::Reply).await
        }
        JobKind::Goodbye { reason, back } => {
            let chat_id = job
                .chat_id
                .ok_or_else(|| Error::internal("goodbye job without chat"))?;
            if novel_away(engine, chat_id).await? {
                return Ok(());
            }
            run_turn(engine, chat_id, Situation::Goodbye { reason, back }).await
        }
        JobKind::Initiative { user_id, reason } => run_initiative(engine, user_id, reason).await,
        JobKind::CheckBack { said_at, from, .. } => {
            let chat_id = job
                .chat_id
                .ok_or_else(|| Error::internal("check-back job without chat"))?;
            engine.forget_check_back(chat_id).await;
            if engine.attachments_pending(&chat_id) {
                return Ok(());
            }
            run_turn(engine, chat_id, Situation::CheckBack { said_at, from }).await
        }
    }
}

pub(crate) async fn load_chat(engine: &Engine, id: ChatId) -> Result<Chat> {
    engine
        .inner
        .db
        .call(move |c| chats::get(c, &id))
        .await?
        .ok_or_else(|| Error::not_found(format!("chat {id}")))
}

/// Opens or refreshes the session of a chat and pulls in new messages.
/// A new session also reads back to `keep_from` when given. Returns
/// `(fresh, gap since the last exchange, first unread message time)`.
async fn sync_session(
    engine: &Engine,
    chat: &Chat,
    keep_from: Option<DateTime<Utc>>,
) -> Result<(bool, Option<Duration>, Option<DateTime<Utc>>)> {
    let cfg = engine.config();
    let now = engine.now();
    let idle = Duration::minutes(cfg.memory.session_idle_minutes as i64);
    // Platforms report send times that can be a little older than the
    // moment the engine stored the message, so read back with a margin;
    // `absorb` skips what the session has already seen.
    let existing = engine.inner.sessions.lock().ok().and_then(|s| {
        s.get(&chat.id)
            .filter(|s| now - s.last_activity < idle)
            .map(|s| s.synced_at)
    });
    let chat_id = chat.id;
    if let Some(synced_at) = existing {
        let since = synced_at - Duration::minutes(10);
        let new = engine
            .inner
            .db
            .call(move |c| chats::since(c, &chat_id, since))
            .await?;
        if let Ok(mut sessions) = engine.inner.sessions.lock()
            && let Some(s) = sessions.get_mut(&chat.id)
        {
            s.absorb(new.into_iter().filter(|m| m.is_memorable()));
            s.synced_at = now;
            s.chat = chat.clone();
        }
        return Ok((false, None, None));
    }

    // Activation: read the unread messages plus the last few before them.
    let recent = engine
        .inner
        .db
        .call(move |c| chats::recent(c, &chat_id, MAX_UNREAD + 10))
        .await?;
    let recent: Vec<StoredMessage> = recent.into_iter().filter(|m| m.is_memorable()).collect();
    let last_reply = recent.iter().rposition(|m| m.role == Role::Assistant);
    let unread_start = last_reply.map(|i| i + 1).unwrap_or(0);
    let fresh_n = cfg.memory.fresh_context_messages.max(1);
    let mut start = unread_start.min(recent.len().saturating_sub(fresh_n));
    // What she put off when she said she was busy.
    if let Some(i) = keep_from.and_then(|from| recent.iter().position(|m| m.created_at >= from)) {
        start = start.min(i);
    }
    let start = start.max(recent.len().saturating_sub(MAX_UNREAD));
    let context: Vec<StoredMessage> = recent[start..].to_vec();
    let first_unread = recent.get(unread_start).map(|m| m.created_at);
    let gap = last_reply
        .and_then(|i| recent.get(i))
        .map(|m| now - m.created_at);

    let record = engine
        .inner
        .db
        .call(move |c| chats::start_session(c, &chat_id, now))
        .await?;
    let persisted: Option<DateTime<Utc>> = engine
        .inner
        .db
        .call(move |c| oshi_store::settings::get(c, &crate::background::consolidated_key(&chat_id)))
        .await?;
    let tracker =
        oshi_memory::TopicTracker::new(cfg.memory.topic_window, cfg.memory.topic_shift_threshold);
    let mut session = ChatSession::new(
        chat.clone(),
        record.id,
        now,
        tracker,
        engine.inner.watcher.tool_guard(),
    );
    session.absorb(context);
    session.since_consolidation = 0;
    session.consolidated_until = persisted.or_else(|| {
        session
            .context
            .first()
            .map(|m| m.created_at - Duration::milliseconds(1))
    });
    if let Ok(mut sessions) = engine.inner.sessions.lock()
        && let Some(old) = sessions.insert(chat.id, session)
    {
        // The previous session expired without the ticker noticing; close it.
        let _ = engine.inner.background.send(BackgroundJob::EndSession {
            chat_id: chat.id,
            session_id: old.id,
            user_id: old.chat.user_id,
            consolidated_until: old.consolidated_until,
        });
    }
    Ok((true, gap, first_unread))
}

fn latest_user_text(context: &[StoredMessage]) -> String {
    let start = context
        .iter()
        .rposition(|m| m.role == Role::Assistant)
        .map(|i| i + 1)
        .unwrap_or(0);
    context[start..]
        .iter()
        .filter(|m| m.role == Role::User)
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// When the first message she has not answered yet arrived.
fn first_unanswered(context: &[StoredMessage]) -> Option<DateTime<Utc>> {
    let start = context
        .iter()
        .rposition(|m| m.role == Role::Assistant)
        .map(|i| i + 1)
        .unwrap_or(0);
    context[start..]
        .iter()
        .find(|m| m.role == Role::User)
        .map(|m| m.created_at)
}

async fn chat_user(
    engine: &Engine,
    chat: &Chat,
    context: &[StoredMessage],
) -> Result<Option<User>> {
    let uid = chat.user_id.or_else(|| {
        context
            .iter()
            .rev()
            .find_map(|m| m.user_id.filter(|_| m.role == Role::User))
    });
    match uid {
        Some(id) => engine.inner.db.call(move |c| users::get(c, &id)).await,
        None => Ok(None),
    }
}

/// Who else is in her scene, and whether `user` is paying attention, for
/// the novel section.
async fn scene_people(engine: &Engine, user: &User) -> String {
    let mut out = String::new();
    let others = engine.others_here(user.id).await.unwrap_or_default();
    match others.as_slice() {
        [] => {}
        [one] => out.push_str(&format!(" {one} is here too.")),
        [rest @ .., last] => {
            out.push_str(&format!(" {} and {last} are here too.", rest.join(", ")))
        }
    }
    let novel = Platform::new(Platform::NOVEL);
    if engine.user_state(user.id, &novel) == oshi_core::presence::UserState::Idle {
        out.push_str(&format!(
            " {} has gone quiet and seems lost in thought.",
            oshi_core::text::clean_name(&user.display_name)
        ));
    }
    out
}

/// Recent messages with the same person on other apps, last two hours.
async fn elsewhere(engine: &Engine, user: &User, chat: &Chat, tz: chrono_tz::Tz) -> Result<String> {
    let now = engine.now();
    let uid = user.id;
    let current = chat.id;
    let rows = engine
        .inner
        .db
        .call(move |c| {
            let mut out = Vec::new();
            for ch in chats::private_chats_of(c, &uid)? {
                if ch.id == current {
                    continue;
                }
                if ch
                    .last_message_at
                    .is_none_or(|t| now - t > Duration::hours(2))
                {
                    continue;
                }
                let msgs = chats::recent(c, &ch.id, 4)?;
                out.push((ch, msgs));
            }
            Ok(out)
        })
        .await?;
    let mut text = String::new();
    for (ch, msgs) in rows {
        for m in msgs.into_iter().filter(|m| m.is_memorable()) {
            let who = if m.role == Role::Assistant {
                "you"
            } else {
                "them"
            };
            text.push_str(&format!(
                "- on {} ({}), {who}: {}\n",
                ch.platform,
                prompt::when(m.created_at, now, tz),
                truncate_chars(&m.content, 200)
            ));
        }
    }
    Ok(text)
}

#[allow(clippy::too_many_arguments)]
fn situation_text(
    engine: &Engine,
    s: &Situation,
    in_person: bool,
    fresh: bool,
    gap: Option<Duration>,
    first_unread: Option<DateTime<Utc>>,
    user: Option<&User>,
    last_contact: Option<DateTime<Utc>>,
) -> String {
    let p = &engine.inner.prompts;
    let now = engine.now();
    match s {
        Situation::Reply if in_person => {
            if !fresh {
                return String::new();
            }
            let name = user.map(|u| u.display_name.as_str()).unwrap_or("them");
            let gap = gap
                .map(|g| format!(" after {} apart", human_gap(g)))
                .unwrap_or_default();
            // Words said to an empty room, heard only now.
            let waiting = match first_unread {
                Some(first) if now - first >= Duration::minutes(1) => format!(
                    " {name} said the last lines before you were here, {} ago.",
                    human_gap(now - first)
                ),
                _ => String::new(),
            };
            p.render(
                "novel_meet",
                &[("user", name), ("gap", &gap), ("waiting", &waiting)],
            )
        }
        Situation::Reply => {
            let mut parts = Vec::new();
            if fresh {
                let g = gap.map(human_gap).unwrap_or_else(|| "a while".into());
                parts.push(p.render("activation", &[("gap", &g)]));
                if let Some(first) = first_unread
                    && now - first > Duration::minutes(10)
                {
                    let activity = engine.life().block_at(first).label;
                    let waited = human_gap(now - first);
                    parts.push(
                        p.render("returning", &[("activity", &activity), ("waited", &waited)]),
                    );
                }
            }
            parts.join("\n\n")
        }
        Situation::Goodbye { reason, back } => {
            p.render("goodbye", &[("reason", reason), ("back", back)])
        }
        Situation::CheckBack { said_at, .. } => {
            let ago = human_gap((now - *said_at).max(Duration::minutes(1)));
            p.render("check_back", &[("ago", &ago)])
        }
        Situation::Initiative {
            reason: InitiativeReason::WalkedIn,
            ..
        } if in_person => {
            let name = user.map(|u| u.display_name.as_str()).unwrap_or("them");
            let gap = gap
                .map(|g| format!(" after {} apart", human_gap(g)))
                .unwrap_or_default();
            p.render("novel_greet", &[("user", name), ("gap", &gap)])
        }
        Situation::Initiative {
            reason,
            channels,
            preferred,
            ..
        } => {
            let name = user.map(|u| u.display_name.as_str()).unwrap_or("them");
            let last = last_contact
                .map(|t| format!("{} ago", human_gap(now - t)))
                .unwrap_or_else(|| "never".into());
            p.render(
                "initiative",
                &[
                    ("user", name),
                    ("hint", reason.hint()),
                    ("last_contact", &last),
                    ("channels", channels),
                    ("preferred", preferred),
                ],
            )
        }
    }
}

struct TurnContext {
    chat: Chat,
    user: Option<User>,
    tools: Vec<ToolSpec>,
    /// She has time for one quick answer; she leaves right after.
    stolen_moment: bool,
    /// She only says she is busy, and writes back at this time.
    busy_later: Option<DateTime<Utc>>,
    /// The first message she has not answered, kept for the check-back.
    put_off_from: Option<DateTime<Utc>>,
    /// Her reply priority for this person, for the check-back.
    priority: f32,
    /// Stickers and photos her tools picked for the reply.
    outgoing: std::sync::Mutex<Vec<Attachment>>,
    /// Avatar motion and expression from `act`, sent with the reply.
    animation: std::sync::Mutex<Option<crate::avatar::Act>>,
    /// She started something that takes her away from the phone now.
    leaving: std::sync::Mutex<Option<String>>,
}

pub(crate) async fn run_turn(engine: &Engine, chat_id: ChatId, situation: Situation) -> Result<()> {
    let cfg = engine.config();
    let chat = load_chat(engine, chat_id).await?;
    let keep_from = match &situation {
        Situation::CheckBack { from, .. } => *from,
        _ => None,
    };
    let (fresh, gap, first_unread) = sync_session(engine, &chat, keep_from).await?;
    let (context, summary) = engine
        .inner
        .sessions
        .lock()
        .ok()
        .and_then(|s| {
            s.get(&chat_id)
                .map(|s| (s.context.clone(), s.summary.clone()))
        })
        .unwrap_or_default();
    let user = chat_user(engine, &chat, &context).await?;
    oshi_core::debug::set_scope_ids(user.as_ref().map(|u| u.id).or(chat.user_id), Some(chat_id));
    if matches!(situation, Situation::Reply)
        && latest_user_text(&context).trim().is_empty()
        && !engine.has_touches(&chat_id)
    {
        // Nothing new to answer (e.g. merged jobs).
        return Ok(());
    }
    if let Situation::CheckBack { said_at, .. } = &situation
        && latest_user_text(&context).trim().is_empty()
        && context
            .iter()
            .any(|m| m.role == Role::Assistant && m.created_at > *said_at)
    {
        // She already wrote back some other way.
        return Ok(());
    }
    let relationship = match &user {
        Some(u) => {
            let id = u.id;
            Some(
                engine
                    .inner
                    .db
                    .call(move |c| users::relationship(c, &id))
                    .await?,
            )
        }
        None => None,
    };
    let enabled = |f: &str| user.as_ref().is_some_and(|u| engine.feature_enabled(u, f));
    let tools = tools::for_chat(engine, &chat, user.as_ref(), &enabled).await;
    let in_person = crate::novel::is_novel(&chat.platform);

    // She picks up the phone: how long she stays at it, unless a window
    // is already open (`LifeSim::pick_up`).
    let planned = engine
        .life()
        .presence(engine.now(), chat.platform.as_str(), &engine.emotion());
    let answering = matches!(situation, Situation::Reply | Situation::CheckBack { .. });
    let phone = !in_person && !engine.is_always_online(&chat.platform);
    // They are standing right in front of her in novel mode and texted:
    // she saw them do it, so the phone is in her hand anyway.
    let in_front_at = match (&user, chat.kind) {
        (Some(u), ChatKind::Private) if !in_person && engine.in_front(u.id).await => engine
            .her_scene()
            .and_then(|id| engine.scene(&id))
            .map(|s| s.name),
        _ => None,
    };
    let mut pick = None;
    if phone
        && in_front_at.is_none()
        && !matches!(situation, Situation::Goodbye { .. })
        && engine.window(&chat.platform).is_none()
    {
        let now = engine.now();
        let rel = relationship
            .clone()
            .unwrap_or_else(|| Relationship::new(UserId::new()));
        let seed = stable_hash(&[
            chat_id.to_string().as_bytes(),
            &now.timestamp_millis().to_le_bytes(),
        ]);
        let writing_first = matches!(situation, Situation::Initiative { .. });
        let mut p = engine.life().pick_up(
            now,
            chat.platform.as_str(),
            &rel,
            &engine.emotion(),
            writing_first,
            seed,
        );
        // Back as promised: no second "later".
        if matches!(situation, Situation::CheckBack { .. }) && matches!(p, PickUp::Busy { .. }) {
            p = PickUp::OneMessage;
        }
        // On her way out after a goodbye: one more line at most.
        let leaving = engine
            .inner
            .presence
            .lock()
            .is_ok_and(|m| m.get(&chat.platform).is_some_and(|t| t.leaving));
        if leaving && p.until().is_some() {
            p = PickUp::OneMessage;
        }
        if let PickUp::Window { until, reason } = &p {
            let w = Window {
                until: *until,
                reason: reason.clone(),
            };
            engine.open_window(&chat.platform, w).await;
        }
        tracing::debug!(chat = %chat_id, pick = ?p, "she picked up the phone");
        if let Some(d) = engine.debug_log().when_on() {
            let what = match &p {
                PickUp::Window { until, reason } => {
                    format!(
                        "stays at the phone until {} ({reason})",
                        until.format("%H:%M")
                    )
                }
                PickUp::OneMessage => "one quick message".to_string(),
                PickUp::Busy { check_back } => {
                    format!(
                        "only says she is busy, back at {}",
                        check_back.format("%H:%M")
                    )
                }
            };
            d.record(
                oshi_core::debug::kind::WINDOW,
                None,
                Some(chat_id),
                format!("picked up on {}: {what}", chat.platform),
                serde_json::json!({
                    "pick": p,
                    "platform": chat.platform,
                    "writing_first": writing_first,
                    "leaving": leaving,
                    "seed": seed,
                    "block": engine.life().block_at(now),
                    "mood": engine.emotion().describe(),
                }),
            );
        }
        pick = Some(p);
    }
    // One quick message, then the phone goes down again.
    let stolen_moment = matches!(pick, Some(PickUp::OneMessage));
    let busy_later = match &pick {
        Some(PickUp::Busy { check_back }) if answering => Some(*check_back),
        _ => None,
    };
    let put_off_from = first_unanswered(&context);
    let priority = relationship.as_ref().map(|r| r.preference()).unwrap_or(0.0);

    // she is looking at this chat now
    set_online(engine, &chat.platform, true);
    engine.inner.bus.publish(
        Audience::Platform(chat.platform.clone()),
        EngineEvent::Typing {
            platform: chat.platform.clone(),
            external_chat_id: chat.external_id.clone(),
            active: true,
        },
    );

    let result = async {
        let tz = cfg.character.tz();
        let now = engine.now();
        let latest = latest_user_text(&context);
        let recent_text: String = context
            .iter()
            .rev()
            .take(6)
            .rev()
            .map(|m| {
                format!(
                    "{}: {}",
                    if m.role == Role::Assistant {
                        "her"
                    } else {
                        "them"
                    },
                    m.content
                )
            })
            .collect::<Vec<_>>()
            .join("\n");

        let stance = match (&situation, &user) {
            (Situation::Reply, Some(u)) => {
                stance_pass::run(engine, u, chat.platform.as_str(), &latest, &recent_text).await
            }
            _ => String::new(),
        };
        let recalled = if cfg.memory.auto_recall && enabled(feature::MEMORY) {
            let q = if latest.trim().is_empty() {
                recent_text.clone()
            } else {
                latest.clone()
            };
            match engine
                .inner
                .long
                .recall(
                    &q,
                    user.as_ref().map(|u| u.id),
                    cfg.memory.recall_top_k,
                    cfg.memory.recall_min_score,
                    now,
                )
                .await
            {
                Ok(r) => oshi_memory::render_recalled(&r, tz),
                Err(e) => {
                    tracing::debug!(error = %e, "auto recall failed");
                    String::new()
                }
            }
        } else {
            String::new()
        };
        let (profile, elsewhere_text, last_contact) = match &user {
            Some(u) => {
                let id = u.id;
                let last = engine
                    .inner
                    .db
                    .call(move |c| chats::last_interaction(c, &id))
                    .await?;
                (
                    engine.about_user(u).await,
                    elsewhere(engine, u, &chat, tz).await.unwrap_or_default(),
                    last,
                )
            }
            None => (String::new(), String::new(), None),
        };
        let life = engine.life();
        // Inside a window she has time for the phone, whatever the block says.
        let glancing = !in_person && engine.window(&chat.platform).is_none();
        let mut now_block = life.describe_now_with(now, glancing);
        if let Some(p) = engine.block_prompt(&life, now) {
            now_block.push('\n');
            now_block.push_str(&p);
        }
        let place = if in_person {
            if let Some((at, why)) = engine.leaving_soon(now) {
                now_block.push_str(&format!(
                    "\nYou will have to go around {} ({why}).",
                    at.with_timezone(&tz).format("%H:%M")
                ));
            }
            match (
                engine.her_scene().and_then(|id| engine.scene(&id)),
                &user,
                engine.her_trip(now),
            ) {
                // On the way there together: the place is not reached yet.
                (Some(scene), Some(u), Some(trip)) => {
                    let others = scene_people(engine, u).await;
                    let left = (trip.arrive - now).num_minutes().max(1) as u32;
                    engine.inner.prompts.render(
                        "novel_trip",
                        &[
                            ("user", &u.display_name),
                            ("scene", &scene.name),
                            ("how", trip.mode.phrase()),
                            ("left", &oshi_travel::route::human_minutes(left)),
                            ("others", &others),
                        ],
                    )
                }
                (Some(scene), Some(u), None) => {
                    let others = scene_people(engine, u).await;
                    engine.inner.prompts.render(
                        "novel",
                        &[
                            ("user", &u.display_name),
                            ("scene", &scene.name),
                            ("description", scene.description.trim()),
                            ("others", &others),
                        ],
                    )
                }
                _ => String::new(),
            }
        } else {
            if let Some((at, why)) = engine.offline_at(&chat.platform)
                && at - now < Duration::minutes(45)
            {
                now_block.push_str(&format!(
                    "\nYou will have to stop chatting around {} ({why}).",
                    at.with_timezone(&tz).format("%H:%M")
                ));
            }
            // What the app shows of them, unless they are right there.
            match (&user, chat.kind, &in_front_at) {
                (Some(u), ChatKind::Private, None) => {
                    let seen = engine.presence_lines(u, &chat.platform, tz);
                    if !seen.is_empty() {
                        now_block.push('\n');
                        now_block.push_str(&seen);
                    }
                    String::new()
                }
                (Some(u), ChatKind::Private, Some(scene)) => format!(
                    "You are at {scene}, and {} is standing right in front of you with their phone.",
                    oshi_core::text::clean_name(&u.display_name)
                ),
                _ => String::new(),
            }
        };
        // Where she lives and how she gets around, once her home is set
        // or she can look trips up.
        if tools.iter().any(|t| t.name == crate::travel::TRAVEL_TIME)
            || engine
                .role_place(oshi_travel::PlaceRole::Home)
                .is_some()
        {
            now_block.push('\n');
            now_block.push_str(&engine.getting_around());
        }
        if let (Some(u), ChatKind::Private) = (&user, chat.kind)
            && let Some(w) = engine.whereabouts(u.id).await
        {
            let line = crate::whereabouts::whereabouts_line(
                &w,
                &oshi_core::text::clean_name(&u.display_name),
                now,
                tz,
            );
            if !line.is_empty() {
                now_block.push('\n');
                now_block.push_str(&line);
            }
        }
        if let Some(plans) = life.plans_line(now, 4) {
            now_block.push('\n');
            now_block.push_str(&plans);
            if tools
                .iter()
                .any(|t| t.name == crate::activities::CHANGE_ACTIVITY)
            {
                now_block.push_str(" When one moves or falls through, change it with change_activity.");
            }
        }
        let events = engine.event_lines(&chat, user.as_ref(), now);
        if !events.is_empty() {
            now_block.push('\n');
            now_block.push_str(&events);
        }
        let emotion_block = engine
            .inner
            .emotion_engine
            .read()
            .map(|e| e.prompt_block(&engine.emotion()))
            .unwrap_or_default();
        let with_user = match (&user, chat.kind) {
            (_, ChatKind::Group | ChatKind::Channel) => {
                format!(" in the group {}", chat.title.clone().unwrap_or_default())
            }
            (Some(u), _) => format!(" with {}", u.display_name),
            (None, _) => String::new(),
        };
        let core = engine.inner.prompts.render(
            "core",
            &[
                ("name", &cfg.character.name),
                ("platform", &chat.platform.label()),
                ("chat_kind", chat.kind.as_str()),
                ("with_user", &with_user),
            ],
        );
        let mut situation_block = situation_text(
            engine,
            &situation,
            in_person,
            fresh,
            gap,
            first_unread,
            user.as_ref(),
            last_contact,
        );
        // "busy with sushi at Sushi Ko (eating)" inside an activity.
        let doing = match &engine.life().block_at(now).planned {
            Some(p) if p.title != planned.activity_label => {
                format!("busy with {} ({})", p.title, planned.activity_label)
            }
            Some(p) => format!("busy with {}", p.title),
            None => planned.activity_label.clone(),
        };
        if stolen_moment && answering {
            let busy = engine.inner.prompts.render("busy", &[("activity", &doing)]);
            situation_block = format!("{situation_block}\n\n{busy}").trim().to_string();
        }
        if let Some(at) = busy_later {
            let back = at.with_timezone(&tz).format("%H:%M").to_string();
            let busy = engine
                .inner
                .prompts
                .render("busy_later", &[("activity", &doing), ("back", &back)]);
            situation_block = format!("{situation_block}\n\n{busy}").trim().to_string();
        }
        if let (Some(scene), Some(u)) = (&in_front_at, &user)
            && answering
        {
            let text = engine.inner.prompts.render(
                "texting_in_person",
                &[
                    ("user", &u.display_name),
                    ("scene", scene),
                    ("app", &chat.platform.label()),
                ],
            );
            situation_block = format!("{situation_block}\n\n{text}").trim().to_string();
        }
        // A calendar follow-up says what she wants to ask about.
        if let (
            Situation::Initiative {
                reason: oshi_life::InitiativeReason::CalendarFollowUp,
                user_id,
                ..
            },
            Some(u),
        ) = (&situation, &user)
            && let Some(f) = engine.pending_followup(*user_id, now).await
        {
            let ago = human_gap(now - f.ended_at);
            let text = engine.inner.prompts.render(
                "calendar_follow_up",
                &[
                    ("user", &u.display_name),
                    ("event", &f.summary),
                    ("ago", &ago),
                ],
            );
            situation_block = format!("{situation_block}\n\n{text}").trim().to_string();
        }
        // An invite or talk about one of her events says which one.
        if let (Situation::Initiative { reason, .. }, Some(u)) = (&situation, &user)
            && reason.is_event()
            && let Some(text) = engine.event_cue(u, *reason, now).await
        {
            situation_block = format!("{situation_block}\n\n{text}").trim().to_string();
        }
        // Touches on her avatar since her last line.
        if in_person {
            let touches = engine.take_touches(&chat.id);
            if !touches.is_empty() {
                let text = engine
                    .inner
                    .prompts
                    .render("avatar_touch", &[("touches", &touches.join(" "))]);
                situation_block = format!("{situation_block}\n\n{text}").trim().to_string();
            }
        }
        // Small models follow the end of the prompt best.
        let locale = user.as_ref().map(|u| u.locale.as_str());
        let mut language = prompt::chat_language(&context, locale);
        if language.is_none() {
            // A fresh session may show only her own messages.
            let older = engine
                .inner
                .db
                .call(move |c| chats::recent(c, &chat_id, 40))
                .await
                .unwrap_or_default();
            language = prompt::chat_language(&older, locale);
        }
        let closing = match (&situation, language) {
            (Situation::Reply, lang) => {
                let lang = lang.unwrap_or("the language of the newest message");
                let p = &engine.inner.prompts;
                p.render(
                    "reply",
                    &[("name", &cfg.character.name), ("language", lang)],
                )
            }
            (_, Some(lang)) => engine
                .inner
                .prompts
                .render("language", &[("language", lang)]),
            (_, None) => String::new(),
        };
        situation_block = format!("{situation_block}\n\n{closing}").trim().to_string();
        if in_person && !place.is_empty() {
            let close = engine.inner.prompts.render("novel_close", &[]);
            situation_block = format!("{situation_block}\n{close}").trim().to_string();
        }
        let personality = engine.personality_for_prompt();
        let plans = match (&user, chat.kind) {
            (Some(u), ChatKind::Private) => engine.calendar_block(u, now).await,
            _ => String::new(),
        };
        let input = PromptInput {
            personality: &personality,
            chat: &chat,
            user: user.as_ref(),
            relationship: relationship.as_ref(),
            now_block,
            place,
            emotion_block,
            short_memory: engine.inner.short.read().unwrap_or_default(),
            profile,
            summary: &summary,
            recalled,
            elsewhere: elsewhere_text,
            plans,
            stance,
            reminders: engine.inner.watcher.reminders(),
            situation: situation_block,
            context: &context,
            tz,
            now,
        };
        let messages = prompt::build(input, core);
        let ctx = TurnContext {
            chat: chat.clone(),
            user: user.clone(),
            tools,
            stolen_moment,
            busy_later,
            put_off_from,
            priority,
            outgoing: Default::default(),
            animation: Default::default(),
            leaving: Default::default(),
        };
        generate_and_deliver(engine, &ctx, messages, &situation).await
    }
    .await;

    engine.inner.bus.publish(
        Audience::Platform(chat.platform.clone()),
        EngineEvent::Typing {
            platform: chat.platform.clone(),
            external_chat_id: chat.external_id.clone(),
            active: false,
        },
    );
    result
}

/// Fits the request into the context window by dropping the oldest
/// conversation messages (the session itself is compacted later).
fn fit_budget(model: &ModelHandle, messages: &mut Vec<ChatMessage>) -> bool {
    let window = model.context_window() as usize;
    let reserve = model.max_output_tokens() as usize + 256;
    let total = |m: &[ChatMessage]| {
        m.iter()
            .map(|x| estimate_tokens(&x.content) + 6)
            .sum::<usize>()
    };
    let mut trimmed = false;
    while total(messages) + reserve > window && messages.len() > 3 {
        messages.remove(1);
        trimmed = true;
    }
    trimmed
}

async fn generate_and_deliver(
    engine: &Engine,
    ctx: &TurnContext,
    base: Vec<ChatMessage>,
    situation: &Situation,
) -> Result<()> {
    let cfg = engine.config();
    let mut model = engine.llm().chat.clone();
    let mut messages = base;
    if fit_budget(&model, &mut messages) {
        request_compaction(engine, ctx.chat.id, "context window full");
    }
    let mut guard = engine
        .inner
        .sessions
        .lock()
        .ok()
        .and_then(|mut s| {
            s.get_mut(&ctx.chat.id)
                .map(|s| std::mem::replace(&mut s.tool_guard, engine.inner.watcher.tool_guard()))
        })
        .unwrap_or_else(|| engine.inner.watcher.tool_guard());
    guard.begin_turn(engine.now());

    let mut scratch: Vec<ChatMessage> = Vec::new();
    let mut attempt: u32 = 0;
    let mut rounds = 0usize;
    let mut tools_allowed = true;
    let mut promised_retry = false;
    let mut leave_reason: Option<String> = None;
    let max_retries = cfg.watcher.max_retries;

    let final_text = 'outer: loop {
        rounds += 1;
        if rounds > MAX_TOOL_ROUNDS {
            tools_allowed = false;
        }
        let mut req = messages.clone();
        req.extend(scratch.iter().cloned());
        let tool_specs: &[ToolSpec] = if tools_allowed { &ctx.tools } else { &[] };
        let mut stream = match model.stream(req, tool_specs).await {
            Ok(s) => s,
            Err(e) if oshi_llm::is_context_overflow(&e) && attempt < max_retries => {
                // The server's window is smaller than the profile says.
                engine.record_incident(
                    Incident::new(IncidentKind::ContextOverflow, e.to_string()),
                    Some(ctx.chat.id),
                );
                attempt += 1;
                model.profile.context_window = (model.profile.context_window / 4 * 3).max(2048);
                messages = flush_context(engine, ctx, &messages, "").await;
                scratch.clear();
                request_compaction(engine, ctx.chat.id, "context overflow");
                continue;
            }
            Err(e) => {
                engine.record_incident(
                    Incident::new(IncidentKind::ProviderError, e.to_string()),
                    Some(ctx.chat.id),
                );
                return Err(e);
            }
        };
        let mut monitor = engine.inner.watcher.stream_monitor();
        let mut incident: Option<Incident> = None;
        let mut done = None;
        while let Some(ev) = stream.next().await {
            match ev {
                Ok(StreamEvent::Delta(d)) => {
                    if let Some(i) = monitor.push(&d) {
                        incident = Some(i);
                        break;
                    }
                }
                Ok(StreamEvent::Done(resp)) => {
                    done = Some(resp);
                    break;
                }
                Err(e) => {
                    incident = Some(Incident {
                        kind: IncidentKind::ProviderError,
                        detail: e.to_string(),
                    });
                    break;
                }
            }
        }
        drop(stream);
        if incident.is_none()
            && let Some(r) = &done
        {
            // A reply that only calls tools, or only sends a sticker, has no text.
            let queued = ctx.outgoing.lock().map(|o| !o.is_empty()).unwrap_or(false);
            incident = monitor.check_final().filter(|i| {
                i.kind != IncidentKind::EmptyReply || (r.tool_calls.is_empty() && !queued)
            });
        }
        let resp = done.unwrap_or_default();

        if let Some(inc) = incident {
            let kind = inc.kind;
            engine.record_incident(inc, Some(ctx.chat.id));
            let text = monitor.text().to_string();
            let plan = oshi_watcher::plan_recovery(kind, &text, attempt, &cfg.watcher);
            note_recovery(engine, kind, &plan, attempt, &text);
            match plan {
                Recovery::Continue => {}
                Recovery::Truncate { at } => {
                    let cut = text.get(..at).unwrap_or(&text).trim().to_string();
                    if !cut.is_empty() {
                        break 'outer cut;
                    }
                    attempt += 1;
                    continue;
                }
                Recovery::Retry {
                    temperature_delta,
                    note,
                } => {
                    attempt += 1;
                    model.profile.temperature =
                        (model.profile.temperature + temperature_delta).clamp(0.1, 1.5);
                    append_system_note(&mut messages, &note);
                    continue;
                }
                Recovery::FlushAndRetry { note } => {
                    attempt += 1;
                    messages = flush_context(engine, ctx, &messages, &note).await;
                    scratch.clear();
                    guard.reset();
                    continue;
                }
                Recovery::Abort { reason } => {
                    return Err(Error::unavailable(format!("reply abandoned: {reason}")));
                }
            }
        }

        if !resp.tool_calls.is_empty() && tools_allowed {
            let mut assistant = ChatMessage::assistant(resp.content.clone());
            assistant.tool_calls = resp.tool_calls.clone();
            scratch.push(assistant);
            for raw in &resp.tool_calls {
                let now = engine.now();
                match guard.inspect(raw, &ctx.tools, now) {
                    ToolVerdict::Run {
                        call,
                        corrections,
                        notice,
                    } => {
                        if !corrections.is_empty() {
                            engine
                                .inner
                                .watcher
                                .note_corrections(&call.name, &corrections);
                            engine.record_incident(
                                Incident {
                                    kind: IncidentKind::MalformedToolCall,
                                    detail: format!("auto-corrected call to `{}`", call.name),
                                },
                                Some(ctx.chat.id),
                            );
                        }
                        let started = std::time::Instant::now();
                        let mut out = execute_tool(engine, ctx, &call, &mut leave_reason).await;
                        if let Some(d) = engine.debug_log().when_on() {
                            note_tool(d, ctx, raw, &call, &corrections, &out, started.elapsed());
                        }
                        // Sending, acting, walking and planning are actions: the same
                        // call may come again later.
                        if matches!(
                            call.name.as_str(),
                            tools::SEND_STICKER
                                | tools::SEND_PHOTO
                                | tools::ACT
                                | tools::GO_TO
                                | crate::whereabouts::NOTE_WHEREABOUTS
                                | crate::activities::START_ACTIVITY
                                | crate::activities::CHANGE_ACTIVITY
                                | crate::life_events::ANSWER_INVITE
                        ) {
                            guard.forget(&call);
                        }
                        if let Some(n) = notice {
                            out.push_str("\n\n");
                            out.push_str(&n);
                        }
                        scratch.push(ChatMessage::tool(raw.id.clone(), out));
                    }
                    ToolVerdict::Reject { message, incident }
                    | ToolVerdict::Duplicate {
                        message, incident, ..
                    } => {
                        engine.record_incident(incident, Some(ctx.chat.id));
                        scratch.push(ChatMessage::tool(raw.id.clone(), message));
                    }
                    ToolVerdict::Limit { message, incident } => {
                        engine.record_incident(incident, Some(ctx.chat.id));
                        scratch.push(ChatMessage::tool(raw.id.clone(), message));
                        tools_allowed = false;
                    }
                    ToolVerdict::Flush {
                        message, incident, ..
                    } => {
                        engine.record_incident(incident, Some(ctx.chat.id));
                        attempt += 1;
                        if attempt > max_retries {
                            return Err(Error::unavailable(
                                "reply abandoned after repeated tool loops",
                            ));
                        }
                        messages = flush_context(engine, ctx, &messages, &message).await;
                        scratch.clear();
                        guard.reset();
                        guard.begin_turn(now);
                        continue 'outer;
                    }
                }
            }
            continue;
        }

        let text = prompt::strip_echoed_tag(&resp.content);
        let text = text.trim();
        let text = text[..oshi_watcher::truncation_point(text, cfg.watcher.max_reply_chars)]
            .trim()
            .to_string();
        if let Some(prev) = repeats_earlier_reply(&messages, &text) {
            engine.record_incident(
                Incident::new(
                    IncidentKind::Loop,
                    format!("same as an earlier reply: {}", truncate_chars(&prev, 80)),
                ),
                Some(ctx.chat.id),
            );
            let plan =
                oshi_watcher::plan_recovery(IncidentKind::Loop, &text, attempt, &cfg.watcher);
            note_recovery(engine, IncidentKind::Loop, &plan, attempt, &text);
            match plan {
                Recovery::Retry {
                    temperature_delta,
                    note,
                } => {
                    attempt += 1;
                    model.profile.temperature =
                        (model.profile.temperature + temperature_delta.abs()).clamp(0.1, 1.5);
                    append_system_note(
                        &mut messages,
                        &format!(
                            "{note} You already wrote \"{}\". Say something new.",
                            truncate_chars(&prev, 200)
                        ),
                    );
                    continue;
                }
                Recovery::FlushAndRetry { note } => {
                    attempt += 1;
                    messages = flush_context(engine, ctx, &messages, &note).await;
                    scratch.clear();
                    guard.reset();
                    continue;
                }
                // Out of retries: a repeated line is still better than silence.
                _ => break text,
            }
        }
        let queued = ctx.outgoing.lock().map(|o| !o.is_empty()).unwrap_or(false);
        // Asked for a sticker or a photo and answered with words only:
        // remind her once that only the tool sends it.
        if !queued
            && !promised_retry
            && tools_allowed
            && let Some(tool) = asked_to_send(&messages, &ctx.tools)
        {
            promised_retry = true;
            engine.record_incident(
                Incident::new(
                    IncidentKind::MalformedToolCall,
                    format!("asked for a {tool} and answered without calling it"),
                ),
                Some(ctx.chat.id),
            );
            append_system_note(
                &mut messages,
                &format!(
                    "They asked you to send it. Call {tool} now in this reply, together with a short line; words alone send nothing."
                ),
            );
            continue;
        }
        if text.trim().is_empty() && !queued {
            let inc = Incident {
                kind: IncidentKind::EmptyReply,
                detail: format!("finish reason {:?}", resp.finish_reason),
            };
            engine.record_incident(inc, Some(ctx.chat.id));
            let plan = oshi_watcher::recovery_for(IncidentKind::EmptyReply, attempt, max_retries);
            note_recovery(engine, IncidentKind::EmptyReply, &plan, attempt, "");
            match plan {
                Recovery::Abort { reason } => return Err(Error::unavailable(reason)),
                _ => {
                    attempt += 1;
                    if resp.finish_reason == FinishReason::Length {
                        model.profile.max_output_tokens =
                            model.profile.max_output_tokens.saturating_mul(2).min(4096);
                    }
                    tools_allowed = false;
                    continue;
                }
            }
        }
        break text;
    };

    // put the guard back
    if let Ok(mut s) = engine.inner.sessions.lock()
        && let Some(s) = s.get_mut(&ctx.chat.id)
    {
        s.tool_guard = guard;
    }

    let (final_text, attachments) =
        crate::media::outgoing_for(engine, &ctx.outgoing, &ctx.tools, &final_text).await;
    // Motion names typed as an action instead of an `act` call.
    let final_text = if ctx.tools.iter().any(|t| t.name == tools::ACT) {
        let (text, act) = engine.act_from_text(&final_text, &ctx.chat.id.to_string());
        if let (Some(act), Ok(mut slot)) = (act, ctx.animation.lock())
            && slot.is_none()
        {
            *slot = Some(act);
        }
        text
    } else {
        final_text
    };
    // Only a gesture, nothing said: play it, store no empty line.
    if final_text.trim().is_empty() && attachments.is_empty() {
        let animation = ctx.animation.lock().ok().and_then(|mut a| a.take());
        if let (Some(a), Some(uid)) = (animation, ctx.chat.user_id) {
            engine.publish_animation(ctx.chat.id, uid, a);
        }
        return after_turn(engine, ctx, situation, &[], leave_reason).await;
    }
    // Two jobs for the same chat can produce the same answer; the second
    // one is dropped instead of sent again.
    if attachments.is_empty() && already_said_last(engine, ctx.chat.id, &final_text).await {
        engine.record_incident(
            Incident::new(
                IncidentKind::Loop,
                format!(
                    "dropped a reply equal to the last one: {}",
                    truncate_chars(&final_text, 80)
                ),
            ),
            Some(ctx.chat.id),
        );
        return Ok(());
    }
    let sent = deliver(
        engine,
        &ctx.chat,
        ctx.user.as_ref().map(|u| u.id),
        &final_text,
        attachments,
    )
    .await?;
    // Sent right after the line, so both start together on the client.
    let animation = ctx.animation.lock().ok().and_then(|mut a| a.take());
    if let (Some(a), Some(uid)) = (animation, ctx.chat.user_id) {
        engine.publish_animation(ctx.chat.id, uid, a);
    }
    after_turn(engine, ctx, situation, &sent, leave_reason).await
}

/// True when the newest message of the chat is hers and says the same.
async fn already_said_last(engine: &Engine, chat: ChatId, text: &str) -> bool {
    let text = text.trim();
    // Short lines like "ok" or "hi" may repeat on purpose.
    if oshi_core::text::words(text).len() < 4 {
        return false;
    }
    let Ok(last) = engine
        .inner
        .db
        .call(move |c| chats::recent(c, &chat, 1))
        .await
    else {
        return false;
    };
    last.first().is_some_and(|m| {
        m.origin == Origin::Character
            && (m.content.trim() == text || oshi_core::text::jaccard(&m.content, text) >= 0.95)
    })
}

/// Her last few replies in this request; returns one that `text` repeats.
fn repeats_earlier_reply(messages: &[ChatMessage], text: &str) -> Option<String> {
    if oshi_core::text::words(text).len() < 4 {
        return None;
    }
    messages
        .iter()
        .rev()
        .filter(|m| m.role == ChatRole::Assistant)
        .take(3)
        .find(|m| oshi_core::text::jaccard(&m.content, text) >= 0.85)
        .map(|m| m.content.clone())
}

fn append_system_note(messages: &mut [ChatMessage], note: &str) {
    if let Some(first) = messages.first_mut()
        && first.role == ChatRole::System
        && !note.is_empty()
    {
        first.content.push_str("\n\n");
        first.content.push_str(note);
    }
}

/// The send tool the newest message asks for ("send me a sticker", "can
/// you show me a photo"), when she has it here.
fn asked_to_send(messages: &[ChatMessage], tools: &[ToolSpec]) -> Option<&'static str> {
    let last = messages.iter().rev().find(|m| m.role == ChatRole::User)?;
    // Only the newest line of a merged turn counts.
    let text = last.content.lines().last().unwrap_or("").to_lowercase();
    let asks = [
        "send",
        "show",
        "share",
        "mandami",
        "manda",
        "give me",
        "can i see",
        "let me see",
    ]
    .iter()
    .any(|w| text.contains(w));
    if !asks {
        return None;
    }
    let has = |n: &str| tools.iter().any(|t| t.name == n);
    if has(tools::SEND_STICKER) && text.contains("sticker") {
        return Some(tools::SEND_STICKER);
    }
    let photo = ["photo", "picture", "pic", "foto"]
        .iter()
        .any(|w| text.contains(w));
    if has(tools::SEND_PHOTO) && photo {
        return Some(tools::SEND_PHOTO);
    }
    None
}

/// Watcher asked for a flush: drop the working context and rebuild the
/// request from the system prompt and the last few messages only.
async fn flush_context(
    engine: &Engine,
    ctx: &TurnContext,
    messages: &[ChatMessage],
    note: &str,
) -> Vec<ChatMessage> {
    let keep = engine.config().memory.fresh_context_messages.max(1);
    if let Ok(mut s) = engine.inner.sessions.lock()
        && let Some(s) = s.get_mut(&ctx.chat.id)
    {
        s.flush(keep);
    }
    let mut out: Vec<ChatMessage> = Vec::new();
    if let Some(sys) = messages.first().filter(|m| m.role == ChatRole::System) {
        let mut sys = sys.clone();
        sys.content.push_str("\n\n");
        sys.content
            .push_str(&engine.inner.prompts.render("flush", &[]));
        if !note.is_empty() {
            sys.content.push('\n');
            sys.content.push_str(note);
        }
        out.push(sys);
    }
    let tail: Vec<ChatMessage> = messages
        .iter()
        .skip(1)
        .rev()
        .take(keep)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    out.extend(tail);
    if out.last().is_none_or(|m| m.role != ChatRole::User) {
        out.push(ChatMessage::user("[continue]"));
    }
    out
}

/// A tool call for the debug log: what the model sent, what ran after
/// the watcher's corrections, what came back and how long it took.
fn note_tool(
    d: &oshi_core::debug::DebugLog,
    ctx: &TurnContext,
    raw: &oshi_llm::RawToolCall,
    call: &ToolCall,
    corrections: &[oshi_watcher::Correction],
    out: &str,
    took: std::time::Duration,
) {
    let owner = ctx
        .tools
        .iter()
        .find(|t| t.name == call.name)
        .map(|t| match &t.owner {
            ToolOwner::Module(m) => format!("module {m}"),
            _ => "engine".to_string(),
        });
    d.record(
        oshi_core::debug::kind::TOOL,
        ctx.user.as_ref().map(|u| u.id),
        Some(ctx.chat.id),
        format!(
            "{}: {} ({} ms)",
            call.name,
            truncate_chars(&out.split_whitespace().collect::<Vec<_>>().join(" "), 100),
            took.as_millis()
        ),
        serde_json::json!({
            "name": call.name,
            "id": call.id,
            "owner": owner,
            "sent": { "name": raw.name, "arguments": raw.arguments },
            "arguments": call.arguments,
            "corrections": corrections,
            "result": out,
            "duration_ms": took.as_millis() as u64,
        }),
    );
}

/// What the watcher decided after an incident, for the debug log.
fn note_recovery(engine: &Engine, kind: IncidentKind, plan: &Recovery, attempt: u32, text: &str) {
    if let Some(d) = engine.debug_log().when_on() {
        let action = serde_json::to_value(plan).unwrap_or_default();
        let name = action["action"].as_str().unwrap_or("?").to_string();
        d.record(
            oshi_core::debug::kind::RECOVERY,
            None,
            None,
            format!("{}: {name} (attempt {})", kind.as_str(), attempt + 1),
            serde_json::json!({ "incident": kind.as_str(), "attempt": attempt, "plan": action, "text": text }),
        );
    }
}

async fn execute_tool(
    engine: &Engine,
    ctx: &TurnContext,
    call: &ToolCall,
    leave: &mut Option<String>,
) -> String {
    let arg = |k: &str| {
        call.arguments
            .get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let spec = ctx.tools.iter().find(|t| t.name == call.name);
    match spec.map(|s| &s.owner) {
        Some(ToolOwner::Module(module_id)) => {
            let call_id = format!("{}-{}", call.id, MessageId::new());
            let rx = engine.inner.tools.expect(&call_id);
            engine.inner.bus.publish(
                Audience::Module(module_id.clone()),
                EngineEvent::ToolInvoke {
                    call_id: call_id.clone(),
                    module_id: module_id.clone(),
                    tool: call.name.clone(),
                    arguments: call.arguments.clone(),
                    chat_id: Some(ctx.chat.id),
                    user_id: ctx.user.as_ref().map(|u| u.id),
                },
            );
            match tokio::time::timeout(tools::MODULE_TOOL_TIMEOUT, rx).await {
                Ok(Ok(ToolResult { content, ok, .. })) => {
                    if ok {
                        content
                    } else {
                        format!("That did not work: {content}")
                    }
                }
                _ => {
                    engine.inner.tools.forget(&call_id);
                    "That did not work right now.".into()
                }
            }
        }
        _ => match call.name.as_str() {
            tools::RECALL => {
                let q = arg("query");
                let only_user = call
                    .arguments
                    .get("about_this_person")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let user = if only_user {
                    ctx.user.as_ref().map(|u| u.id)
                } else {
                    None
                };
                let cfg = engine.config();
                match engine
                    .inner
                    .long
                    .recall(
                        &q,
                        user,
                        cfg.memory.recall_top_k,
                        cfg.memory.recall_min_score * 0.8,
                        engine.now(),
                    )
                    .await
                {
                    Ok(r) if !r.is_empty() => oshi_memory::render_recalled(&r, cfg.character.tz()),
                    Ok(_) => "You cannot remember anything about that.".into(),
                    Err(_) => "Your memory is foggy right now.".into(),
                }
            }
            tools::TOPIC_CHANGED => {
                let topic = arg("new_topic");
                request_compaction(engine, ctx.chat.id, &format!("topic changed: {topic}"));
                "Noted.".into()
            }
            tools::SEND_MESSAGE => {
                // Only the person in this chat; anyone else gets a plain answer.
                let refused = match &ctx.user {
                    Some(u) => engine.cannot_write_to(u, &arg("to")).await,
                    None => None,
                };
                match refused {
                    Some(why) => why,
                    None => send_elsewhere(engine, ctx, &arg("platform"), &arg("text")).await,
                }
            }
            crate::contacts::LOOK_UP if spec.is_some() => {
                engine
                    .look_up(ctx.chat.kind, ctx.user.as_ref(), &arg("name"))
                    .await
            }
            tools::SEND_STICKER => {
                crate::media::queue_sticker(&ctx.outgoing, &ctx.tools, &arg("emoji"))
            }
            tools::SEND_PHOTO => {
                crate::media::queue_photo(
                    engine,
                    &ctx.outgoing,
                    &ctx.tools,
                    call.arguments.get("photo"),
                )
                .await
            }
            tools::LEAVE => {
                *leave = Some(arg("reason"));
                "Okay. Say goodbye in your reply.".into()
            }
            crate::whereabouts::NOTE_WHEREABOUTS => match &ctx.user {
                Some(u) if spec.is_some() => {
                    engine
                        .note_said(u, &ctx.chat.platform, &arg("place"), &arg("until"))
                        .await
                }
                _ => "You cannot do that here.".into(),
            },
            crate::travel::TRAVEL_TIME if spec.is_some() => {
                let who = crate::contacts::Asker::in_chat(ctx.user.as_ref(), ctx.chat.kind);
                engine.travel_call(&call.arguments, &who).await
            }
            crate::activities::START_ACTIVITY
            | crate::activities::CHANGE_ACTIVITY
            | crate::activities::ACTIVITY_HISTORY
                if spec.is_some() =>
            {
                let (text, leaving) = engine
                    .activity_call(&call.name, &ctx.chat, ctx.user.as_ref(), &call.arguments)
                    .await;
                if let (Some(why), Ok(mut slot)) = (leaving, ctx.leaving.lock()) {
                    *slot = Some(why);
                }
                text
            }
            crate::life_events::ANSWER_INVITE if spec.is_some() => {
                engine
                    .answer_invite_call(&ctx.chat, ctx.user.as_ref(), &call.arguments)
                    .await
            }
            tools::GO_TO => match &ctx.user {
                Some(u) if spec.is_some() => {
                    engine
                        .novel_go_together(&ctx.chat, u, arg("scene").trim())
                        .await
                }
                _ => "You cannot do that here.".into(),
            },
            tools::ACT if spec.is_some() => match engine.act_args(&call.arguments, &call.id) {
                Ok(act) => {
                    if let Ok(mut slot) = ctx.animation.lock() {
                        // One per reply; a later call replaces what it names.
                        let a = slot.get_or_insert_with(Default::default);
                        if act.motion.is_some() {
                            a.motion = act.motion;
                            a.tracks = act.tracks;
                            a.duration_ms = act.duration_ms;
                        }
                        if act.expression.is_some() {
                            a.expression = act.expression;
                        }
                        if act.skin.is_some() {
                            a.skin = act.skin;
                        }
                    }
                    "Done. It shows while you say your line.".into()
                }
                Err(e) => e,
            },
            other => format!("There is no tool called `{other}`."),
        },
    }
}

async fn send_elsewhere(engine: &Engine, ctx: &TurnContext, platform: &str, text: &str) -> String {
    let Some(user) = &ctx.user else {
        return "You cannot do that here.".into();
    };
    if text.trim().is_empty() {
        return "The message was empty.".into();
    }
    let uid = user.id;
    let chats = engine
        .inner
        .db
        .call(move |c| chats::private_chats_of(c, &uid))
        .await
        .unwrap_or_default();
    // Novel chats are in person: nothing can be sent there from afar.
    let active: Vec<Platform> = engine
        .active_platforms()
        .into_iter()
        .filter(|p| !crate::novel::is_novel(p))
        .collect();
    let target = chats.iter().find(|c| {
        c.platform.as_str().eq_ignore_ascii_case(platform.trim()) && active.contains(&c.platform)
    });
    match target {
        Some(chat) => match deliver(engine, chat, Some(uid), text, Vec::new()).await {
            Ok(_) => format!("Sent on {}.", chat.platform),
            Err(_) => "It did not go through.".into(),
        },
        None => {
            let options: Vec<String> = chats
                .iter()
                .filter(|c| active.contains(&c.platform))
                .map(|c| c.platform.to_string())
                .collect();
            format!(
                "You cannot reach them on {platform}. You can reach them on: {}.",
                if options.is_empty() {
                    "only this chat".into()
                } else {
                    options.join(", ")
                }
            )
        }
    }
}

/// Splits a reply into chat bubbles where she would naturally hit send.
fn bubbles(platform: &Platform, text: &str) -> Vec<String> {
    if !platform.is_realtime() || platform.as_str() == Platform::NOVEL {
        return vec![text.to_string()];
    }
    let parts: Vec<String> = text
        .split("\n\n")
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() <= 1 || parts.len() > 4 || parts.iter().any(|p| p.chars().count() > 400) {
        return vec![text.trim().to_string()];
    }
    parts
}

/// Stores and sends a reply. Attachments go with the last bubble, or alone
/// when the text is empty. Returns the stored messages.
pub(crate) async fn deliver(
    engine: &Engine,
    chat: &Chat,
    user: Option<UserId>,
    text: &str,
    attachments: Vec<Attachment>,
) -> Result<Vec<StoredMessage>> {
    let energy = engine.emotion().energy;
    let mut out = Vec::new();
    let parts = bubbles(&chat.platform, text);
    let last = parts.len().saturating_sub(1);
    let mut attachments = Some(attachments);
    for (i, part) in parts.into_iter().enumerate() {
        let atts = if i == last {
            attachments.take().unwrap_or_default()
        } else {
            Vec::new()
        };
        let now = engine.now() + Duration::milliseconds(i as i64);
        // About 5-8 characters per second on a phone, slower when tired.
        // Novel mode: how long she speaks, about 12-16 per second.
        let cps = if crate::novel::is_novel(&chat.platform) {
            12.0 + 4.0 * energy as f64
        } else {
            5.0 + 3.0 * energy as f64
        };
        let typing_ms = ((part.chars().count() as f64 / cps) * 1000.0).clamp(600.0, 9000.0) as u64;
        let stored = StoredMessage {
            id: MessageId::new(),
            chat_id: chat.id,
            user_id: None,
            role: Role::Assistant,
            origin: Origin::Character,
            platform: chat.platform.clone(),
            content: crate::media::outgoing_content(&part, &atts),
            created_at: now,
            external_id: None,
            meta: if atts.is_empty() {
                serde_json::json!({})
            } else {
                serde_json::json!({ "attachments": crate::media::attachments_meta(&atts, &[]) })
            },
        };
        let row = stored.clone();
        engine
            .inner
            .db
            .call(move |c| chats::insert_message(c, &row))
            .await?;
        engine.note_media_uses(&atts, chat.id).await;
        engine.inner.bus.publish(
            Audience::Platform(chat.platform.clone()),
            EngineEvent::MessageOutbound {
                message: OutboundMessage {
                    id: stored.id,
                    chat_id: chat.id,
                    platform: chat.platform.clone(),
                    external_chat_id: chat.external_id.clone(),
                    text: part,
                    attachments: atts,
                    reply_to_external_id: None,
                    typing_ms,
                },
                user_id: user.or(chat.user_id),
            },
        );
        out.push(stored);
    }
    if let Ok(mut s) = engine.inner.sessions.lock()
        && let Some(s) = s.get_mut(&chat.id)
    {
        s.absorb(out.clone());
        s.fresh = false;
    }
    Ok(out)
}

pub(crate) fn request_compaction(engine: &Engine, chat: ChatId, reason: &str) {
    let mut send = false;
    if let Ok(mut s) = engine.inner.sessions.lock()
        && let Some(s) = s.get_mut(&chat)
        && s.compaction_requested.is_none()
        && !s.compacting
    {
        s.compaction_requested = Some(reason.to_string());
        send = true;
    }
    if send {
        let _ = engine.inner.background.send(BackgroundJob::Compact {
            chat_id: chat,
            reason: reason.to_string(),
        });
    }
}

pub(crate) fn set_online(engine: &Engine, platform: &Platform, online: bool) {
    // In novel mode presence is where she is, kept by `novel_sync`.
    if engine.is_always_online(platform) || crate::novel::is_novel(platform) {
        return;
    }
    let now = engine.now();
    let life = engine.life();
    let state = life.presence(now, platform.as_str(), &engine.emotion());
    let changed = engine
        .inner
        .presence
        .lock()
        .map(|mut m| {
            let t = m.entry(platform.clone()).or_insert(crate::PresenceTrack {
                online: !online,
                until: now,
                leaving: false,
                away_until: None,
                window: None,
            });
            let changed = t.online != online;
            t.online = online;
            t.until = match t.window.as_ref().filter(|w| w.until > now) {
                Some(w) if online => w.until,
                _ => state.until,
            };
            if online {
                t.leaving = false;
            }
            changed
        })
        .unwrap_or(false);
    if changed {
        let until = engine
            .inner
            .presence
            .lock()
            .ok()
            .and_then(|m| m.get(platform).map(|t| t.until))
            .unwrap_or(state.until);
        if let Some(d) = engine.debug_log().when_on() {
            d.record(
                oshi_core::debug::kind::PRESENCE,
                None,
                None,
                format!(
                    "{} on {platform} until {} ({})",
                    if online { "online" } else { "offline" },
                    until.format("%H:%M"),
                    state.activity_label
                ),
                serde_json::json!({ "platform": platform, "online": online, "until": until,
                                    "planned": state, "window": engine.window(platform) }),
            );
        }
        engine.inner.bus.publish(
            Audience::Platform(platform.clone()),
            EngineEvent::Presence {
                platform: platform.clone(),
                online,
                until: Some(until),
                activity: Some(state.activity_label),
            },
        );
    }
}

async fn after_turn(
    engine: &Engine,
    ctx: &TurnContext,
    situation: &Situation,
    sent: &[StoredMessage],
    leave: Option<String>,
) -> Result<()> {
    let cfg = engine.config();
    let now = engine.now();
    if crate::novel::is_novel(&ctx.chat.platform) {
        engine.novel_touch(ctx.chat.id, now);
    }
    let reply: String = sent
        .iter()
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let (user_text, said_at, consolidate) = engine
        .inner
        .sessions
        .lock()
        .ok()
        .and_then(|mut s| {
            s.get_mut(&ctx.chat.id).map(|s| {
                s.last_activity = now;
                let before: Vec<StoredMessage> = s
                    .context
                    .iter()
                    .filter(|m| !sent.iter().any(|x| x.id == m.id))
                    .cloned()
                    .collect();
                let text = latest_user_text(&before);
                let consolidate = s.since_consolidation >= 20;
                (text, first_unanswered(&before), consolidate)
            })
        })
        .unwrap_or_default();

    let bg = &engine.inner.background;
    if let Some(u) = &ctx.user {
        // Private chats where she may note where people go.
        let whereabouts = (ctx.chat.kind == ChatKind::Private
            && !user_text.trim().is_empty()
            && ctx
                .tools
                .iter()
                .any(|t| t.name == crate::whereabouts::NOTE_WHEREABOUTS))
        .then(|| (ctx.chat.platform.clone(), said_at.unwrap_or(now)));
        // Private chats where she plans activities: a plan she agreed to
        // without the tool.
        let plans = (ctx.chat.kind == ChatKind::Private
            && !user_text.trim().is_empty()
            && ctx
                .tools
                .iter()
                .any(|t| t.name == crate::activities::START_ACTIVITY))
        .then(|| (ctx.chat.id, said_at.unwrap_or(now)));
        // Private chats where she waits for their answer to an invite.
        let invites = (ctx.chat.kind == ChatKind::Private
            && !user_text.trim().is_empty()
            && ctx
                .tools
                .iter()
                .any(|t| t.name == crate::life_events::ANSWER_INVITE))
        .then(|| (ctx.chat.id, said_at.unwrap_or(now)));
        let _ = bg.send(BackgroundJob::Appraise {
            user_id: u.id,
            user_text: user_text.clone(),
            reply: reply.clone(),
            whereabouts,
            plans,
            invites,
        });
    }
    if !user_text.trim().is_empty() {
        let _ = bg.send(BackgroundJob::ObserveTopic {
            chat_id: ctx.chat.id,
            text: user_text,
        });
    }
    if consolidate {
        let _ = bg.send(BackgroundJob::Consolidate {
            chat_id: ctx.chat.id,
            until: now,
            summary: None,
        });
    }

    // She started something that takes her away now: she said so already.
    let off_to = ctx
        .leaving
        .lock()
        .ok()
        .and_then(|l| l.clone())
        .filter(|_| !crate::novel::is_novel(&ctx.chat.platform));
    if off_to.is_some() {
        engine.close_window(&ctx.chat.platform).await;
    }
    let goodbye = matches!(situation, Situation::Goodbye { .. })
        || ctx.stolen_moment
        || ctx.busy_later.is_some()
        || off_to.is_some();
    if goodbye || leave.is_some() {
        let grace = Duration::seconds(cfg.life.goodbye_grace_seconds as i64);
        if let Ok(mut s) = engine.inner.sessions.lock()
            && let Some(s) = s.get_mut(&ctx.chat.id)
        {
            s.goodbye = Some(GoodbyeState {
                said_at: now,
                offline_at: now + grace,
            });
        }
        if leave.is_some() && crate::novel::is_novel(&ctx.chat.platform) {
            engine.novel_left(now, grace);
        } else if leave.is_some()
            && let Ok(mut m) = engine.inner.presence.lock()
        {
            let t = m
                .entry(ctx.chat.platform.clone())
                .or_insert(crate::PresenceTrack {
                    online: true,
                    until: now,
                    leaving: true,
                    away_until: None,
                    window: None,
                });
            t.leaving = true;
            t.away_until = Some(now + grace + Duration::minutes(45));
        }
        if leave.is_some() && !crate::novel::is_novel(&ctx.chat.platform) {
            // She chose to put the phone down.
            engine.close_window(&ctx.chat.platform).await;
        }
    }
    if let Some(at) = ctx.busy_later
        && let Some(said_at) = sent.iter().map(|m| m.created_at).max()
    {
        engine
            .promise_check_back(CheckBack {
                chat_id: ctx.chat.id,
                platform: ctx.chat.platform.clone(),
                user_id: ctx.user.as_ref().map(|u| u.id),
                at: at.max(said_at),
                said_at,
                from: ctx.put_off_from,
                priority: ctx.priority,
            })
            .await?;
    }
    if let Situation::Initiative {
        user_id, reason, ..
    } = situation
    {
        crate::life::note_initiative(engine, *user_id, now).await?;
        if *reason == InitiativeReason::EventInvite
            && let Some(at) = sent.iter().map(|m| m.created_at).max()
        {
            engine.invite_sent(*user_id, &ctx.chat, at).await;
        }
    }
    Ok(())
}

/// Picks the chat to write in and runs an initiative turn.
async fn run_initiative(engine: &Engine, user_id: UserId, reason: InitiativeReason) -> Result<()> {
    let cfg = engine.config();
    let uid = user_id;
    let chats_of = engine
        .inner
        .db
        .call(move |c| chats::private_chats_of(c, &uid))
        .await?;
    let mut active = engine.active_platforms();
    // In novel mode she speaks first only to someone standing in front of her.
    let with_her = engine.in_front(user_id).await;
    if !with_her {
        active.retain(|p| !crate::novel::is_novel(p));
    }
    if reason == InitiativeReason::WalkedIn {
        // A greeting is said in person, or not at all.
        active.retain(crate::novel::is_novel);
        if let Some(c) = chats_of
            .iter()
            .find(|c| crate::novel::is_novel(&c.platform))
        {
            let id = c.id;
            let last = engine
                .inner
                .db
                .call(move |db| chats::recent(db, &id, 10))
                .await?;
            // They spoke first: the reply greets them.
            let spoke = last
                .iter()
                .rev()
                .find(|m| m.is_memorable())
                .is_some_and(|m| m.role == Role::User);
            if spoke || engine.inner.scheduler.has_job_for(&id) {
                return Ok(());
            }
        }
    }
    let mut candidates: Vec<Chat> = chats_of
        .into_iter()
        .filter(|c| active.contains(&c.platform))
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    candidates.sort_by_key(|c| {
        (
            !crate::novel::is_novel(&c.platform),
            cfg.character.platform_rank(c.platform.as_str()),
            std::cmp::Reverse(c.last_message_at),
        )
    });
    let chosen = candidates[0].clone();
    let channels = candidates
        .iter()
        .map(|c| c.platform.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    run_turn(
        engine,
        chosen.id,
        Situation::Initiative {
            user_id,
            reason,
            channels,
            preferred: chosen.platform.to_string(),
        },
    )
    .await
}
