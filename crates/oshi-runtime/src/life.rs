//! Life tick. Moves her day forward: mood decay and loneliness, going
//! online and offline per platform (with a goodbye first when she is in a
//! conversation), ending availability windows, spontaneous messages, and
//! closing idle sessions.

use chrono::{DateTime, Duration, Utc};
use oshi_core::Result;
use oshi_core::event::{Audience, EngineEvent};
use oshi_core::feature;
use oshi_core::ids::{ChatId, UserId};
use oshi_core::platform::Platform;
use oshi_core::rng::stable_hash;
use oshi_core::user::{User, UserRole};
use oshi_life::{InitiativeContext, InitiativeDecision, InitiativeReason};
use oshi_store::{chats, settings, users};
use serde::{Deserialize, Serialize};

use crate::background::BackgroundJob;
use crate::scheduler::{Job, JobKind};
use crate::{Engine, PresenceTrack};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct InitiativeLog {
    last: Option<DateTime<Utc>>,
    day: String,
    count: u32,
}

pub(crate) fn initiative_key(user: &UserId) -> String {
    format!("life.initiative.{user}")
}

/// The date in her time zone, as the initiative log counts days.
pub(crate) fn her_day(engine: &Engine, now: DateTime<Utc>) -> String {
    now.with_timezone(&engine.config().character.tz())
        .format("%Y-%m-%d")
        .to_string()
}

/// Users she is talking with now, promised to write back to, or already
/// plans to write to.
pub(crate) fn busy_users(engine: &Engine) -> Vec<UserId> {
    let mut busy: Vec<UserId> = engine
        .inner
        .sessions
        .lock()
        .map(|s| s.values().filter_map(|s| s.chat.user_id).collect())
        .unwrap_or_default();
    busy.extend(
        engine
            .inner
            .scheduler
            .pending()
            .into_iter()
            .filter_map(|j| match j.kind {
                JobKind::Initiative { user_id, .. } => Some(user_id),
                // She promised to write back; that comes first.
                JobKind::CheckBack { user_id, .. } => user_id,
                _ => None,
            }),
    );
    busy
}

/// Whether she may write first to `u`: not while they are already talking,
/// and not when a message to them is already queued.
pub(crate) fn may_write_first(engine: &Engine, u: &User, busy: &[UserId]) -> bool {
    u.enabled
        && u.role != UserRole::Guest
        && engine.feature_enabled(u, feature::INITIATIVE)
        && !busy.contains(&u.id)
}

/// What the initiative rules see for `u`. `today` is [`her_day`] of
/// `now`. `None` when she has no private chat with them to write in.
pub(crate) async fn initiative_context(
    engine: &Engine,
    u: &User,
    now: DateTime<Utc>,
    today: &str,
    tick: Duration,
    roll: f64,
) -> Result<Option<InitiativeContext>> {
    let uid = u.id;
    let key = initiative_key(&uid);
    let (relationship, last_interaction, log, has_chat) = engine
        .inner
        .db
        .call(move |c| {
            Ok((
                users::relationship(c, &uid)?,
                chats::last_interaction(c, &uid)?,
                settings::get::<InitiativeLog>(c, &key)?.unwrap_or_default(),
                !chats::private_chats_of(c, &uid)?.is_empty(),
            ))
        })
        .await?;
    if !has_chat {
        return Ok(None);
    }
    Ok(Some(InitiativeContext {
        now,
        user_timezone: u.timezone.as_deref().and_then(|t| t.parse().ok()),
        relationship,
        emotion: engine.emotion(),
        last_interaction,
        last_initiative: log.last,
        initiatives_today: if log.day == today { log.count } else { 0 },
        tick,
        roll,
    }))
}

/// Queues a message she writes first.
pub(crate) fn queue_initiative(
    engine: &Engine,
    scheduled: &mut Vec<Job>,
    ctx: &InitiativeContext,
    user_id: UserId,
    reason: InitiativeReason,
) {
    let job = Job {
        chat_id: None,
        platform: None,
        kind: JobKind::Initiative { user_id, reason },
        priority: ctx.relationship.preference(),
        created_at: ctx.now,
        not_before: ctx.now,
        on_presence: false,
    };
    scheduled.push(job.clone());
    engine.queue(
        job,
        &format!("she writes first: {}", reason.as_str()),
        || {
            serde_json::json!({
                "roll": ctx.roll,
                "relationship": ctx.relationship,
                "last_interaction": ctx.last_interaction,
                "last_initiative": ctx.last_initiative,
                "initiatives_today": ctx.initiatives_today,
                "mood": ctx.emotion.describe(),
            })
        },
    );
}

pub(crate) async fn note_initiative(
    engine: &Engine,
    user: UserId,
    now: DateTime<Utc>,
) -> Result<()> {
    let day = her_day(engine, now);
    engine
        .inner
        .db
        .call(move |c| {
            let key = initiative_key(&user);
            let mut log: InitiativeLog = settings::get(c, &key)?.unwrap_or_default();
            if log.day != day {
                log.day = day;
                log.count = 0;
            }
            log.count += 1;
            log.last = Some(now);
            settings::set(c, &key, &log, now)
        })
        .await
}

/// What one life tick did.
#[derive(Debug, Clone, Default)]
pub struct TickReport {
    /// Goodbye and initiative jobs it scheduled.
    pub scheduled: Vec<Job>,
    /// Chat sessions it closed (each one is consolidated in the background).
    pub sessions_ended: usize,
}

impl Engine {
    /// Runs one life tick now, as if `step` had passed since the last one.
    /// Meant for simulations on a manual clock: advance the clock, call
    /// this, wait for [`Engine::is_idle`]. Set `life.tick_seconds` high so
    /// the timed ticker stays out of the way.
    pub async fn tick_life_once(&self, step: Duration) -> Result<TickReport> {
        // n = 1 skips the periodic chores (backfill, pruning) of the timed ticker
        let report = tick(self, step.num_seconds().max(1) as u64, 1).await?;
        self.persist_state().await?;
        Ok(report)
    }

    /// Jobs waiting in the reply scheduler.
    pub fn pending_jobs(&self) -> Vec<Job> {
        self.inner.scheduler.pending()
    }

    /// No turn is running or ready to start and the background worker
    /// has nothing queued.
    pub fn is_idle(&self) -> bool {
        let now = self.now();
        let s = &self.inner.scheduler;
        !s.is_busy()
            && !s.has_startable(now, &|p: &Platform| self.is_online(p))
            && !self
                .inner
                .background_active
                .load(std::sync::atomic::Ordering::SeqCst)
    }
}

pub(crate) async fn ticker(engine: Engine) {
    let mut shutdown = engine.shutdown_rx();
    let mut ticks: u64 = 0;
    loop {
        let secs = engine.config().life.tick_seconds.max(5);
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_secs(secs)) => {}
            _ = shutdown.changed() => break,
        }
        ticks += 1;
        let e = engine.clone();
        match tokio::spawn(async move { tick(&e, secs, ticks).await }).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => tracing::warn!(error = %e, "life tick failed"),
            Err(e) => tracing::error!(error = %e, "life tick panicked"),
        }
    }
}

async fn tick(engine: &Engine, tick_secs: u64, n: u64) -> Result<TickReport> {
    let now = engine.now();
    let mut report = TickReport::default();
    let cfg = engine.config();
    let life = engine.life();

    // 1. mood follows time: decay, energy, loneliness
    let last_contact = engine
        .inner
        .db
        .call(|c| {
            Ok(chats::list(c)?
                .into_iter()
                .filter_map(|ch| ch.last_message_at)
                .max())
        })
        .await?;
    let hours_alone = last_contact
        .map(|t| (now - t).num_minutes() as f32 / 60.0)
        .unwrap_or(0.0);
    let state = engine.inner.emotion_engine.read().ok().map(|e| {
        let s = e.decay(&engine.emotion(), now, Some(life.energy_target(now)));
        e.idle_drift(&s, hours_alone, now)
    });
    if let Some(s) = state {
        engine.set_emotion_state(s);
    }

    // Debug mode: her plan for the day, once.
    engine.debug_day(now);
    // Activities start, move on to their next part and end.
    engine.activity_tick(now).await;
    // Her events: invites close when they start, she notes how they went.
    engine.event_tick(now).await;
    // Who is around: idle pages, closed pages, the minutes after a message.
    engine.refresh_presence().await;
    // Novel mode: where she is follows her day even with life off.
    if let Err(e) = engine.novel_sync().await {
        tracing::warn!(error = %e, "novel sync failed");
    }
    // Calendars are read in the background so a slow server never holds
    // up the tick.
    if cfg.calendar.enabled
        && !engine
            .inner
            .calendar_busy
            .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        // Cleared on drop, even if the read panics, so reading never stops.
        struct Done(Engine);
        impl Drop for Done {
            fn drop(&mut self) {
                self.0
                    .inner
                    .calendar_busy
                    .store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let done = Done(engine.clone());
        tokio::spawn(async move {
            done.0.sync_due_calendars(now).await;
            drop(done);
        });
    }
    if cfg.life.enabled {
        presence(engine, now, &mut report.scheduled).await?;
        if cfg.life.events {
            engine.event_roll_tick(now).await;
        }
        if cfg.life.initiative {
            engine.event_initiatives(now, &mut report.scheduled).await?;
            calendar_followups(engine, now, &mut report.scheduled).await?;
            initiative(engine, now, tick_secs, &mut report.scheduled).await?;
        }
    }
    report.sessions_ended = expire_sessions(engine, now);

    if n.is_multiple_of(5) {
        engine.persist_state().await?;
    }
    if n.is_multiple_of(30) {
        let _ = engine.inner.background.send(BackgroundJob::Backfill);
    }
    if n.is_multiple_of(60) {
        if let Err(e) = engine.prune_media().await {
            tracing::warn!(error = %e, "media retention failed");
        }
        engine.debug_prune().await;
    }
    if n.is_multiple_of(240) {
        match engine.prune_activities(now).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(n, "old activities forgotten"),
            Err(e) => tracing::warn!(error = %e, "activity retention failed"),
        }
        let week = now - Duration::days(7);
        let month = now - Duration::days(30);
        engine
            .inner
            .db
            .call(move |c| {
                settings::prune_emotion_log(c, week)?;
                oshi_store::incidents::prune(c, month)
            })
            .await?;
    }
    engine.inner.scheduler.wake();
    Ok(report)
}

async fn presence(engine: &Engine, now: DateTime<Utc>, scheduled: &mut Vec<Job>) -> Result<()> {
    let cfg = engine.config();
    let life = engine.life();
    let mood = engine.emotion();
    let busy = engine.inner.scheduler.is_busy();
    for platform in engine.active_platforms() {
        // Novel presence is where she is; `novel_sync` handles it.
        if engine.is_always_online(&platform) || crate::novel::is_novel(&platform) {
            continue;
        }
        let planned = life.presence(now, platform.as_str(), &mood);
        let (current, leaving, away_until, window) = engine
            .inner
            .presence
            .lock()
            .ok()
            .and_then(|m| {
                m.get(&platform)
                    .map(|t| (t.online, t.leaving, t.away_until, t.window.clone()))
            })
            .unwrap_or((false, false, None, None));
        let away = away_until.is_some_and(|t| t > now);
        // She answered and is still at the phone.
        let in_window = window.as_ref().is_some_and(|w| w.until > now);
        let want_online = (planned.online && !away) || in_window;
        // A window that ran out says why she puts the phone down, once.
        let ended = window.filter(|w| w.until <= now);
        if ended.is_some() && (want_online || !current) {
            engine.close_window(&platform).await;
        }

        if want_online && !current {
            crate::turn::set_online(engine, &platform, true);
            engine.inner.scheduler.wake();
            continue;
        }
        if want_online || !current {
            continue;
        }

        // She should go offline. Never cut a reply short.
        if busy {
            continue;
        }
        let talking = talking_chats(engine, &platform, now);
        if talking.is_empty() {
            go_offline(engine, &platform, planned.until, &planned.activity_label).await;
            continue;
        }
        let all_said = talking.iter().all(|(_, g)| g.is_some_and(|off| off <= now));
        if all_said {
            go_offline(engine, &platform, planned.until, &planned.activity_label).await;
            continue;
        }
        if !leaving {
            // Ask at the end of the window she just left; a fixed look back
            // misses it when ticks are longer than that.
            let reason = match &ended {
                Some(w) => w.reason.clone(),
                None => {
                    let left = planned.since.min(now) - Duration::seconds(1);
                    life.next_offline(left, platform.as_str(), &mood)
                        .map(|(_, r)| r)
                        .unwrap_or_else(|| planned.activity_label.clone())
                }
            };
            let back = planned
                .until
                .with_timezone(&cfg.character.tz())
                .format("%H:%M")
                .to_string();
            for (chat_id, said) in &talking {
                if said.is_none() {
                    let job = Job {
                        chat_id: Some(*chat_id),
                        platform: Some(platform.clone()),
                        kind: JobKind::Goodbye {
                            reason: reason.clone(),
                            back: back.clone(),
                        },
                        priority: 10.0,
                        created_at: now,
                        not_before: now,
                        on_presence: false,
                    };
                    scheduled.push(job.clone());
                    engine.queue(job, "she has to go and says goodbye", || {
                        serde_json::json!({ "reason": reason, "back": back,
                                            "planned": planned, "window_ended": ended })
                    });
                }
            }
            if let Ok(mut m) = engine.inner.presence.lock() {
                m.entry(platform.clone())
                    .or_insert(PresenceTrack {
                        online: true,
                        until: now,
                        leaving: true,
                        away_until: None,
                        window: None,
                    })
                    .leaving = true;
            }
        }
    }
    Ok(())
}

/// Chats on `platform` with an exchange in the last few minutes, with the
/// time she may go offline if she already said goodbye.
fn talking_chats(
    engine: &Engine,
    platform: &Platform,
    now: DateTime<Utc>,
) -> Vec<(ChatId, Option<DateTime<Utc>>)> {
    engine
        .inner
        .sessions
        .lock()
        .map(|s| {
            s.values()
                .filter(|s| {
                    &s.chat.platform == platform && now - s.last_activity < Duration::minutes(5)
                })
                .map(|s| (s.chat.id, s.goodbye.as_ref().map(|g| g.offline_at)))
                .collect()
        })
        .unwrap_or_default()
}

async fn go_offline(engine: &Engine, platform: &Platform, until: DateTime<Utc>, activity: &str) {
    let changed = engine
        .inner
        .presence
        .lock()
        .map(|mut m| {
            let t = m.entry(platform.clone()).or_insert(PresenceTrack {
                online: true,
                until,
                leaving: false,
                away_until: None,
                window: None,
            });
            let changed = t.online;
            t.online = false;
            t.leaving = false;
            t.until = until;
            changed
        })
        .unwrap_or(false);
    engine.close_window(platform).await;
    if changed && let Some(d) = engine.debug_log().when_on() {
        d.record(
            oshi_core::debug::kind::PRESENCE,
            None,
            None,
            format!("offline on {platform} until {} ({activity})", until.format("%H:%M")),
            serde_json::json!({ "platform": platform, "online": false, "until": until, "activity": activity }),
        );
    }
    if changed {
        engine.inner.bus.publish(
            Audience::Platform(platform.clone()),
            EngineEvent::Presence {
                platform: platform.clone(),
                online: false,
                until: Some(until),
                activity: Some(activity.to_string()),
            },
        );
    }
    if let Ok(mut s) = engine.inner.sessions.lock() {
        for s in s.values_mut().filter(|s| &s.chat.platform == platform) {
            s.goodbye = None;
        }
    }
}

/// She asks how something in a person's calendar went, once per event,
/// within the same limits as writing first.
async fn calendar_followups(
    engine: &Engine,
    now: DateTime<Utc>,
    scheduled: &mut Vec<Job>,
) -> Result<()> {
    let due = engine.due_followups(now).await;
    if due.is_empty() {
        return Ok(());
    }
    let life = engine.life();
    let today = her_day(engine, now);
    let busy = busy_users(engine);
    for (u, event) in due {
        tracing::debug!(user = %u.display_name, event = %event.summary, "calendar follow-up due");
        if !may_write_first(engine, &u, &busy) {
            continue;
        }
        let Some(ctx) = initiative_context(engine, &u, now, &today, Duration::zero(), 0.0).await?
        else {
            continue;
        };
        // Talked since it ended: they may have told her already.
        if ctx.last_interaction.is_some_and(|t| t > event.end) {
            engine.claim_followup(&event, now).await;
            continue;
        }
        if !life.may_follow_up(&ctx) {
            tracing::debug!(user = %u.display_name, event = %event.summary, "calendar follow-up waits");
            continue;
        }
        if !engine.claim_followup(&event, now).await {
            continue;
        }
        tracing::info!(user = %u.display_name, event = %event.summary, "she will ask how it went");
        queue_initiative(
            engine,
            scheduled,
            &ctx,
            u.id,
            InitiativeReason::CalendarFollowUp,
        );
    }
    Ok(())
}

async fn initiative(
    engine: &Engine,
    now: DateTime<Utc>,
    tick_secs: u64,
    scheduled: &mut Vec<Job>,
) -> Result<()> {
    let life = engine.life();
    let all = engine.inner.db.call(|c| users::list(c)).await?;
    let today = her_day(engine, now);
    let busy = busy_users(engine);
    for u in all {
        if !may_write_first(engine, &u, &busy) {
            continue;
        }
        let roll = (stable_hash(&[u.id.to_string().as_bytes(), &now.timestamp().to_le_bytes()])
            % 100_000) as f64
            / 100_000.0;
        let tick = Duration::seconds(tick_secs as i64);
        let Some(ctx) = initiative_context(engine, &u, now, &today, tick, roll).await? else {
            continue;
        };
        if let InitiativeDecision::Send {
            reason,
            probability,
        } = life.initiative(&ctx)
        {
            tracing::info!(user = %u.display_name, ?reason, probability, "she decided to write first");
            if let Some(d) = engine.debug_log().when_on() {
                d.record(
                    oshi_core::debug::kind::INITIATIVE,
                    Some(u.id),
                    None,
                    format!(
                        "she writes first to {} ({}, p {probability:.3}, roll {roll:.3})",
                        u.display_name,
                        reason.as_str()
                    ),
                    serde_json::json!({
                        "reason": reason.as_str(),
                        "probability": probability,
                        "roll": roll,
                        "hazard_per_hour": life.hazard_per_hour(&ctx),
                        "tick_seconds": tick_secs,
                    }),
                );
            }
            queue_initiative(engine, scheduled, &ctx, u.id, reason);
        }
    }
    Ok(())
}

fn expire_sessions(engine: &Engine, now: DateTime<Utc>) -> usize {
    let idle = Duration::minutes(engine.config().memory.session_idle_minutes as i64);
    let expired: Vec<crate::session::ChatSession> = match engine.inner.sessions.lock() {
        Ok(mut s) => {
            let ids: Vec<ChatId> = s
                .iter()
                .filter(|(id, s)| {
                    now - s.last_activity >= idle
                        && !s.compacting
                        && !engine.inner.scheduler.has_job_for(id)
                })
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter().filter_map(|id| s.remove(&id)).collect()
        }
        Err(_) => Vec::new(),
    };
    let n = expired.len();
    for s in expired {
        tracing::debug!(chat = %s.chat.id, "session ended");
        let _ = engine.inner.background.send(BackgroundJob::EndSession {
            chat_id: s.chat.id,
            session_id: s.id,
            user_id: s.chat.user_id,
            consolidated_until: s.consolidated_until,
        });
    }
    n
}
