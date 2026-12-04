//! Background upkeep: emotion appraisal, topic tracking, compaction and
//! memory consolidation. Jobs run one at a time and yield to replies, so a
//! single local GPU is not shared between her reply and housekeeping.

use chrono::{DateTime, Duration, Utc};
use oshi_core::Result;
use oshi_core::ids::{ChatId, SessionId, UserId};
use oshi_core::message::{Role, StoredMessage};
use oshi_core::platform::{ChatKind, Platform};
use oshi_emotion::{Appraisal, apply_relationship};
use oshi_memory::maintain::{self, ExtractInput};
use oshi_memory::{TopicTracker, TranscriptLine};
use oshi_store::{chats, settings, users};
use oshi_watcher::{Incident, IncidentKind};
use tokio::sync::mpsc;

use crate::Engine;

#[derive(Debug, Clone)]
pub enum BackgroundJob {
    /// Update her emotions and the relationship after an exchange.
    Appraise {
        user_id: UserId,
        user_text: String,
        reply: String,
        /// Private chats: where the words were said, so the same call can
        /// catch where they said they were going when she did not note it.
        whereabouts: Option<(Platform, DateTime<Utc>)>,
        /// Private chats with her activity tools: the chat and when the
        /// words were said, to catch a plan she agreed to without the tool.
        plans: Option<(ChatId, DateTime<Utc>)>,
        /// Private chats with an invite waiting for an answer: the chat and
        /// when the words were said.
        invites: Option<(ChatId, DateTime<Utc>)>,
    },
    /// Feed the topic tracker; may request a compaction.
    ObserveTopic { chat_id: ChatId, text: String },
    /// Summarize the older part of the session.
    Compact { chat_id: ChatId, reason: String },
    /// Turn recent messages into long memories, profile and short memory updates.
    Consolidate {
        chat_id: ChatId,
        until: DateTime<Utc>,
        summary: Option<String>,
    },
    /// Close an expired session after consolidating what is left.
    EndSession {
        chat_id: ChatId,
        session_id: SessionId,
        user_id: Option<UserId>,
        consolidated_until: Option<DateTime<Utc>>,
    },
    /// Embed memories stored without a vector.
    Backfill,
    /// Plan one of her own events.
    PlanEvent {
        trigger: crate::life_events::PlanTrigger,
    },
    /// Write down how one of her events went.
    EventOutcome { id: oshi_core::ids::ActivityId },
}

/// Memories embedded per backfill job.
const BACKFILL_BATCH: usize = 64;

impl BackgroundJob {
    /// A short name for logs.
    pub fn name(&self) -> &'static str {
        match self {
            BackgroundJob::Appraise { .. } => "appraise",
            BackgroundJob::ObserveTopic { .. } => "observe_topic",
            BackgroundJob::Compact { .. } => "compact",
            BackgroundJob::Consolidate { .. } => "consolidate",
            BackgroundJob::EndSession { .. } => "end_session",
            BackgroundJob::Backfill => "backfill",
            BackgroundJob::PlanEvent { .. } => "plan_event",
            BackgroundJob::EventOutcome { .. } => "event_outcome",
        }
    }

    /// The person and chat the job is about.
    fn ids(&self) -> (Option<UserId>, Option<ChatId>) {
        match self {
            BackgroundJob::Appraise {
                user_id,
                plans,
                invites,
                ..
            } => (Some(*user_id), plans.or(*invites).map(|(c, _)| c)),
            BackgroundJob::ObserveTopic { chat_id, .. }
            | BackgroundJob::Compact { chat_id, .. }
            | BackgroundJob::Consolidate { chat_id, .. } => (None, Some(*chat_id)),
            BackgroundJob::EndSession {
                chat_id, user_id, ..
            } => (*user_id, Some(*chat_id)),
            _ => (None, None),
        }
    }
}

pub(crate) async fn worker(engine: Engine, mut rx: mpsc::UnboundedReceiver<BackgroundJob>) {
    let mut shutdown = engine.shutdown_rx();
    loop {
        let job = tokio::select! {
            j = rx.recv() => j,
            _ = shutdown.changed() => None,
        };
        let Some(job) = job else { break };
        let active = &engine.inner.background_active;
        active.store(true, std::sync::atomic::Ordering::SeqCst);
        // Let replies go first; give up waiting after 30 s.
        for _ in 0..60 {
            let now = engine.now();
            if !engine.inner.scheduler.is_busy() && !engine.inner.scheduler.has_ready(now) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        let name = format!("{job:?}").chars().take(60).collect::<String>();
        let short = job.name();
        let (user, chat) = job.ids();
        let scope = engine.debug_scope(user, chat, format!("background: {short}"));
        let started = std::time::Instant::now();
        let e = engine.clone();
        let out = tokio::spawn(oshi_core::debug::scoped(scope, async move {
            run(&e, job).await
        }))
        .await;
        let outcome = match &out {
            Ok(Ok(())) => "done".to_string(),
            Ok(Err(e)) => format!("failed: {e}"),
            Err(e) => format!("panicked: {e}"),
        };
        match out {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!(job = %name, error = %e, "background job failed"),
            Err(e) => tracing::error!(job = %name, error = %e, "background job panicked"),
        }
        if let Some(d) = engine.debug_log().when_on() {
            let took = started.elapsed().as_secs_f64();
            d.record(
                oshi_core::debug::kind::JOB,
                user,
                chat,
                format!("{short} {outcome} in {took:.1} s"),
                serde_json::json!({ "job": short, "outcome": outcome, "seconds": took }),
            );
        }
        active.store(!rx.is_empty(), std::sync::atomic::Ordering::SeqCst);
    }
}

async fn run(engine: &Engine, job: BackgroundJob) -> Result<()> {
    match job {
        BackgroundJob::Appraise {
            user_id,
            user_text,
            reply,
            whereabouts,
            plans,
            invites,
        } => {
            appraise(
                engine,
                user_id,
                &user_text,
                &reply,
                whereabouts,
                plans,
                invites,
            )
            .await
        }
        BackgroundJob::PlanEvent { trigger } => engine.plan_event(trigger).await.map(|_| ()),
        BackgroundJob::EventOutcome { id } => engine.write_outcome(id).await,
        BackgroundJob::ObserveTopic { chat_id, text } => {
            observe_topic(engine, chat_id, &text).await
        }
        BackgroundJob::Compact { chat_id, reason } => compact(engine, chat_id, &reason).await,
        BackgroundJob::Consolidate {
            chat_id,
            until,
            summary,
        } => consolidate(engine, chat_id, until, summary).await,
        BackgroundJob::EndSession {
            chat_id,
            session_id,
            user_id: _,
            consolidated_until,
        } => {
            let now = engine.now();
            consolidate_range(engine, chat_id, consolidated_until, now, None).await?;
            engine
                .inner
                .db
                .call(move |c| chats::update_session(c, &session_id, None, None, Some(now)))
                .await
        }
        BackgroundJob::Backfill => {
            let n = engine.inner.long.backfill(BACKFILL_BATCH).await?;
            if n > 0 {
                tracing::info!(n, "embedded memories without vectors");
            }
            // A full batch means more may be waiting, e.g. after a model change.
            if n >= BACKFILL_BATCH {
                let _ = engine.inner.background.send(BackgroundJob::Backfill);
            }
            Ok(())
        }
    }
}

async fn appraise(
    engine: &Engine,
    user_id: UserId,
    user_text: &str,
    reply: &str,
    whereabouts: Option<(Platform, DateTime<Utc>)>,
    plans: Option<(ChatId, DateTime<Utc>)>,
    invites: Option<(ChatId, DateTime<Utc>)>,
) -> Result<()> {
    let cfg = engine.config();
    let now = engine.now();
    let appraisal: Appraisal = if cfg.emotion.appraisal {
        let persona = oshi_core::text::truncate_chars(&engine.personality_for_prompt(), 1200);
        let going = if whereabouts.is_some() {
            crate::whereabouts::GOING_RULE
        } else {
            ""
        };
        let plan = match plans {
            Some(_) => {
                let mut rule = crate::activities::PLAN_RULE.to_string();
                if let Some(line) = engine.life().plans_line(now, 4) {
                    rule.push(' ');
                    rule.push_str(&line.replacen("Your plans:", "Her plans:", 1));
                    rule.push_str(" When one of these moves, use its title.");
                }
                rule
            }
            None => String::new(),
        };
        let invite = invites
            .and_then(|_| engine.invite_rule(user_id))
            .unwrap_or_default();
        let system = format!(
            "{}{going}{plan}{invite}\n\nCharacter: {}\n{}\n\nHow she felt before: {}",
            oshi_emotion::appraisal_instructions(),
            cfg.character.name,
            persona,
            engine.emotion().describe()
        );
        let prompt = format!("They said:\n{user_text}\n\nShe answered:\n{reply}");
        match engine
            .llm()
            .background
            .complete_json(&system, &prompt)
            .await
        {
            Ok(v) => {
                if let Some((platform, said_at)) = &whereabouts {
                    engine
                        .whereabouts_from_appraisal(user_id, platform, *said_at, user_text, &v)
                        .await;
                }
                if let Some((chat, said_at)) = plans {
                    let said = format!("{user_text}\n{reply}");
                    engine
                        .activity_from_appraisal(user_id, chat, said_at, &said, &v)
                        .await;
                }
                if let Some((chat, said_at)) = invites {
                    engine
                        .invite_from_appraisal(user_id, chat, said_at, user_text, &v)
                        .await;
                }
                oshi_emotion::parse_appraisal(&v.to_string())
                    .unwrap_or_else(|_| oshi_emotion::heuristic_appraisal(user_text))
            }
            Err(e) => {
                tracing::debug!(error = %e, "appraisal call failed, using heuristic");
                oshi_emotion::heuristic_appraisal(user_text)
            }
        }
    } else {
        oshi_emotion::heuristic_appraisal(user_text)
    };
    let state = engine
        .inner
        .emotion_engine
        .read()
        .map(|e| e.apply(&engine.emotion(), &appraisal, now))
        .unwrap_or_else(|_| engine.emotion());
    engine.set_emotion_state(state);
    let delta = appraisal.relationship.clone();
    engine
        .inner
        .db
        .call(move |c| {
            let rel = users::relationship(c, &user_id)?;
            let rel = apply_relationship(&rel, &delta, now);
            users::upsert_relationship(c, &rel)
        })
        .await
}

async fn observe_topic(engine: &Engine, chat_id: ChatId, text: &str) -> Result<()> {
    if !TopicTracker::counts(text) {
        return Ok(());
    }
    let Some(emb) = engine.llm().embedding.clone() else {
        return Ok(());
    };
    let v = emb.embed_one(text).await?;
    let shift = engine
        .inner
        .sessions
        .lock()
        .ok()
        .and_then(|mut s| s.get_mut(&chat_id).and_then(|s| s.topic_tracker.observe(v)));
    if let Some(sim) = shift {
        crate::turn::request_compaction(engine, chat_id, &format!("topic drift ({sim:.2})"));
    }
    Ok(())
}

fn lines_from(engine: &Engine, msgs: &[StoredMessage], user_name: &str) -> Vec<TranscriptLine> {
    let name = engine.config().character.name;
    msgs.iter()
        .filter(|m| m.is_memorable())
        .map(|m| TranscriptLine {
            at: m.created_at,
            platform: m.platform.clone(),
            speaker: match m.role {
                Role::Assistant => name.clone(),
                _ => m
                    .meta
                    .get("sender")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| user_name.to_string()),
            },
            text: m.content.clone(),
        })
        .collect()
}

async fn compact(engine: &Engine, chat_id: ChatId, reason: &str) -> Result<()> {
    let cfg = engine.config();
    let now = engine.now();
    let snapshot = engine.inner.sessions.lock().ok().and_then(|mut s| {
        s.get_mut(&chat_id).map(|s| {
            s.compacting = true;
            (s.context.clone(), s.summary.clone(), s.id, s.chat.user_id)
        })
    });
    let Some((context, previous, session_id, user_id)) = snapshot else {
        return Ok(());
    };
    let finish = |engine: &Engine| {
        if let Ok(mut s) = engine.inner.sessions.lock()
            && let Some(s) = s.get_mut(&chat_id)
        {
            s.compacting = false;
            s.compaction_requested = None;
        }
    };
    if let Err(inc) = engine.inner.watcher.allow_compaction(chat_id, now) {
        engine.record_incident(inc, Some(chat_id));
        finish(engine);
        return Ok(());
    }
    let keep = cfg.memory.keep_after_compaction;
    if context.len() <= keep + 1 {
        finish(engine);
        return Ok(());
    }
    let older = &context[..context.len() - keep];
    let until = older.last().map(|m| m.created_at).unwrap_or(now);
    let compacted: std::collections::HashSet<oshi_core::ids::MessageId> =
        older.iter().map(|m| m.id).collect();
    let user_name = match user_id {
        Some(id) => engine
            .inner
            .db
            .call(move |c| users::get(c, &id))
            .await?
            .map(|u| u.display_name)
            .unwrap_or_else(|| "them".into()),
        None => "them".into(),
    };
    let lines = lines_from(engine, older, &user_name);
    let summary = maintain::summarize(
        &engine.llm().background,
        &engine.inner.prompts,
        &cfg.character.name,
        &previous,
        &lines,
        cfg.character.tz(),
        180,
    )
    .await;
    let summary = match summary {
        Ok(s) if !s.summary.trim().is_empty() => s,
        Ok(_) | Err(_) => {
            engine.record_incident(
                Incident {
                    kind: IncidentKind::MemoryRejected,
                    detail: format!("compaction produced no summary ({reason})"),
                },
                Some(chat_id),
            );
            finish(engine);
            return Ok(());
        }
    };
    if let Ok(mut s) = engine.inner.sessions.lock()
        && let Some(s) = s.get_mut(&chat_id)
    {
        let topic = (!summary.topic.is_empty()).then(|| summary.topic.clone());
        s.apply_compaction(&compacted, summary.summary.clone(), topic);
        s.compacting = false;
        s.compaction_requested = None;
    }
    let (topic, text) = (summary.topic.clone(), summary.summary.clone());
    engine
        .inner
        .db
        .call(move |c| chats::update_session(c, &session_id, Some(&topic), Some(&text), None))
        .await?;
    tracing::info!(%chat_id, reason, "session compacted");
    consolidate(engine, chat_id, until, Some(summary.summary)).await
}

async fn consolidate(
    engine: &Engine,
    chat_id: ChatId,
    until: DateTime<Utc>,
    summary: Option<String>,
) -> Result<()> {
    let from = engine
        .inner
        .sessions
        .lock()
        .ok()
        .and_then(|s| s.get(&chat_id).and_then(|s| s.consolidated_until));
    consolidate_range(engine, chat_id, from, until, summary).await
}

/// Emotion closest before `t`, so each memory keeps how she felt back then.
async fn emotion_at(engine: &Engine, t: DateTime<Utc>) -> oshi_core::emotion::EmotionState {
    let since = t - Duration::hours(6);
    let history = engine
        .inner
        .db
        .call(move |c| settings::emotion_history(c, since, 500))
        .await
        .unwrap_or_default();
    history
        .into_iter()
        .rev()
        .find(|s| s.updated_at <= t)
        .unwrap_or_else(|| engine.emotion())
}

async fn consolidate_range(
    engine: &Engine,
    chat_id: ChatId,
    from: Option<DateTime<Utc>>,
    until: DateTime<Utc>,
    summary: Option<String>,
) -> Result<()> {
    let cfg = engine.config();
    let chat = crate::turn::load_chat(engine, chat_id).await?;
    let persisted: Option<DateTime<Utc>> = engine
        .inner
        .db
        .call(move |c| settings::get(c, &consolidated_key(&chat_id)))
        .await?;
    let since = match (from, persisted) {
        (Some(a), Some(b)) => a.max(b),
        (a, b) => a.or(b).unwrap_or(until - Duration::hours(12)),
    };
    if since >= until {
        return Ok(());
    }
    let msgs: Vec<StoredMessage> = engine
        .inner
        .db
        .call(move |c| chats::since(c, &chat_id, since))
        .await?
        .into_iter()
        .filter(|m| m.created_at <= until && m.is_memorable())
        .collect();
    if msgs.is_empty() {
        return Ok(());
    }
    let user = match chat.user_id {
        Some(id) => engine.inner.db.call(move |c| users::get(c, &id)).await?,
        None => None,
    };
    let memory_on = user
        .as_ref()
        .is_none_or(|u| engine.feature_enabled(u, oshi_core::feature::MEMORY));
    let user_name = user
        .as_ref()
        .map(|u| u.display_name.clone())
        .unwrap_or_else(|| "them".into());
    let lines = lines_from(engine, &msgs, &user_name);
    let tz = cfg.character.tz();
    let router = engine.llm();
    let llm = &router.background;
    let prompts = &engine.inner.prompts;
    let name = cfg.character.name.clone();

    let mut new_items: Vec<String> = Vec::new();
    if memory_on {
        let mut known = match &user {
            Some(u) => engine.user_profile(&u.id).await.unwrap_or_default(),
            None => String::new(),
        };
        // Recent memories too, so a later session does not store them again.
        if let Some(u) = &user {
            let recent = engine
                .inner
                .long
                .list(oshi_store::MemoryQuery {
                    user_id: Some(u.id),
                    limit: 15,
                    ..Default::default()
                })
                .await
                .unwrap_or_default();
            for m in recent {
                known.push_str(&format!("\n- {}", m.content));
            }
        }
        let drafts = maintain::extract_memories(
            llm,
            prompts,
            ExtractInput {
                name: &name,
                user_name: &user_name,
                user_id: user.as_ref().map(|u| u.id),
                known: &known,
                lines: &lines,
                tz,
                platform: Some(chat.platform.clone()),
                chat_id: Some(chat.id),
            },
        )
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "memory extraction failed");
            Vec::new()
        });
        // The chat or person may have been deleted while the model wrote.
        if !chat_exists(engine, chat_id).await {
            return Ok(());
        }
        let texts: Vec<String> = drafts.iter().map(|d| d.content.clone()).collect();
        for inc in oshi_watcher::memory_guard::check_items(&texts) {
            engine.record_incident(inc, Some(chat_id));
        }
        let mut stored = Vec::new();
        for mut d in drafts {
            // A plan for next week is remembered from when she heard it;
            // its date stays in the sentence.
            let at = d.happened_at.filter(|t| *t <= until).unwrap_or(until);
            d.happened_at = Some(at);
            let emotion = emotion_at(engine, at).await;
            if let Some(m) = engine
                .inner
                .long
                .remember(d, &emotion, engine.now())
                .await?
            {
                new_items.push(m.content.clone());
                stored.push(m);
            }
        }
        // People named in a private chat become contacts, or get the news
        // in their notes; then the new memories are tied to them.
        if let Some(u) = &user
            && chat.kind == ChatKind::Private
        {
            if let Err(e) = engine.people_from_chat(u, chat_id, &lines, until).await {
                tracing::warn!(error = %e, "people from the conversation failed");
            }
            if !chat_exists(engine, chat_id).await {
                return Ok(());
            }
        }
        engine.link_people(user.as_ref(), &stored).await;
        if let Some(u) = &user {
            let current = engine.user_profile(&u.id).await.unwrap_or_default();
            let input = maintain::ProfileInput {
                name: &name,
                user_name: &u.display_name,
                current: &current,
                lines: &lines,
                tz,
                max_chars: cfg.memory.profile_max_chars,
            };
            match maintain::update_profile(llm, prompts, input).await {
                Ok(_) if !chat_exists(engine, chat_id).await => return Ok(()),
                Ok(text) => {
                    let written = match engine.contact_of_user(u.id).await {
                        Ok(Some(k)) => engine.write_notes(&k, &text).await.map(|_| ()),
                        Ok(None) => Ok(()),
                        Err(e) => Err(e),
                    };
                    if let Err(e) = written {
                        engine.record_incident(
                            Incident {
                                kind: IncidentKind::MemoryRejected,
                                detail: format!("profile update: {e}"),
                            },
                            Some(chat_id),
                        );
                    }
                }
                Err(e) => tracing::warn!(error = %e, "profile update failed"),
            }
        }
    }

    // Short memory is about her whole life, so it is updated even when the
    // user opted out of long memory; only the summary line is used then.
    let local = until.with_timezone(&tz).format("%a %-d %b %H:%M");
    let mut events = format!("{local}, {} with {user_name}:\n", chat.platform.label());
    match &summary {
        Some(s) => events.push_str(s),
        None => events.push_str(&maintain::render_transcript(
            &lines[lines.len().saturating_sub(12)..],
            tz,
        )),
    }
    if !new_items.is_empty() {
        events.push_str("\nNew things I learned:\n");
        for i in &new_items {
            events.push_str(&format!("- {i}\n"));
        }
    }
    let current = engine.inner.short.read().unwrap_or_default();
    match maintain::rewrite_short_memory(
        llm,
        prompts,
        &name,
        &current,
        &events,
        engine.inner.short.max_chars(),
        &until.with_timezone(&tz).format("%a %-d %b %Y").to_string(),
    )
    .await
    {
        Ok(_) if !chat_exists(engine, chat_id).await => return Ok(()),
        Ok(text) => {
            if let Err(e) = engine.inner.short.write(&text) {
                engine.record_incident(
                    Incident {
                        kind: IncidentKind::MemoryRejected,
                        detail: format!("short memory: {e}"),
                    },
                    Some(chat_id),
                );
            }
        }
        Err(e) => tracing::warn!(error = %e, "short memory rewrite failed"),
    }

    if let Ok(mut s) = engine.inner.sessions.lock()
        && let Some(s) = s.get_mut(&chat_id)
    {
        s.consolidated_until = Some(until);
        s.since_consolidation = 0;
    }
    let now = engine.now();
    engine
        .inner
        .db
        .call(move |c| settings::set(c, &consolidated_key(&chat_id), &until, now))
        .await
}

async fn chat_exists(engine: &Engine, id: ChatId) -> bool {
    engine
        .inner
        .db
        .call(move |c| chats::get(c, &id))
        .await
        .is_ok_and(|c| c.is_some())
}

/// Settings key holding the last consolidated message time of a chat.
pub(crate) fn consolidated_key(chat: &ChatId) -> String {
    format!("memory.consolidated.{chat}")
}
