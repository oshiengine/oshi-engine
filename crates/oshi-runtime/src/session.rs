//! Working context of one chat.
//!
//! A session starts when she opens a chat after a pause (activation) and
//! ends after `memory.session_idle_minutes` of silence. While it is open,
//! everything said in the chat stays in context. A topic change or a full
//! context window triggers a compaction: the older part becomes a short
//! first-person summary and only the latest messages stay verbatim.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use oshi_core::ids::{MessageId, SessionId};
use oshi_core::message::StoredMessage;
use oshi_core::text::estimate_tokens;
use oshi_memory::TopicTracker;
use oshi_store::chats::Chat;
use oshi_watcher::ToolGuard;

pub struct ChatSession {
    pub chat: Chat,
    pub id: SessionId,
    pub started_at: DateTime<Utc>,
    pub last_activity: DateTime<Utc>,
    /// Summary of the part of the conversation that was compacted away.
    pub summary: String,
    pub topic: Option<String>,
    /// Messages in the working context, chronological.
    pub context: Vec<StoredMessage>,
    /// Every message this session has seen, including compacted ones, so a
    /// sync never brings a summarized message back.
    pub seen: HashSet<MessageId>,
    /// When the message log was last read for this session.
    pub synced_at: DateTime<Utc>,
    pub topic_tracker: TopicTracker,
    pub tool_guard: ToolGuard,
    /// Set by the topic detector or the `topic_changed` tool; handled after the turn.
    pub compaction_requested: Option<String>,
    pub compacting: bool,
    /// Messages since the last memory consolidation.
    pub since_consolidation: usize,
    /// Last message already consolidated into long memory.
    pub consolidated_until: Option<DateTime<Utc>>,
    pub goodbye: Option<GoodbyeState>,
    /// True right after activation, until the first reply is sent.
    pub fresh: bool,
}

#[derive(Debug, Clone)]
pub struct GoodbyeState {
    pub said_at: DateTime<Utc>,
    pub offline_at: DateTime<Utc>,
}

impl ChatSession {
    pub fn new(
        chat: Chat,
        id: SessionId,
        now: DateTime<Utc>,
        tracker: TopicTracker,
        guard: ToolGuard,
    ) -> Self {
        Self {
            chat,
            id,
            started_at: now,
            last_activity: now,
            summary: String::new(),
            topic: None,
            context: Vec::new(),
            seen: HashSet::new(),
            synced_at: now,
            topic_tracker: tracker,
            tool_guard: guard,
            compaction_requested: None,
            compacting: false,
            since_consolidation: 0,
            consolidated_until: None,
            goodbye: None,
            fresh: true,
        }
    }

    /// Appends messages the session has not seen yet, keeping order.
    pub fn absorb(&mut self, msgs: impl IntoIterator<Item = StoredMessage>) -> usize {
        let mut n = 0;
        for m in msgs {
            if self.seen.insert(m.id) {
                if m.is_memorable() {
                    self.since_consolidation += 1;
                }
                self.last_activity = self.last_activity.max(m.created_at);
                self.context.push(m);
                n += 1;
            }
        }
        self.context.sort_by_key(|m| m.created_at);
        n
    }

    pub fn context_tokens(&self) -> usize {
        estimate_tokens(&self.summary)
            + self
                .context
                .iter()
                .map(|m| estimate_tokens(&m.content) + 8)
                .sum::<usize>()
    }

    /// Replaces the summarized messages with `summary`. Messages that
    /// arrived while the summary was written stay in context.
    pub fn apply_compaction(
        &mut self,
        compacted: &HashSet<MessageId>,
        summary: String,
        topic: Option<String>,
    ) {
        self.context.retain(|m| !compacted.contains(&m.id));
        self.summary = summary;
        if topic.is_some() {
            self.topic = topic;
        }
        self.topic_tracker.reset_to_recent();
    }

    /// Drops the working context after the watcher asked for a flush. The
    /// next turn rebuilds it from short memory and the last messages.
    pub fn flush(&mut self, keep_last: usize) {
        let n = self.context.len();
        if n > keep_last {
            self.context.drain(0..n - keep_last);
        }
        self.topic_tracker.clear();
        self.compaction_requested = None;
    }
}
