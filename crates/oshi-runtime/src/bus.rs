//! In-process event bus. The API forwards envelopes to WebSocket clients
//! after filtering them by audience and key scopes.

use std::sync::atomic::{AtomicU64, Ordering};

use oshi_core::event::{Audience, EngineEvent, EventEnvelope};
use oshi_core::time::SharedClock;
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<EventEnvelope>,
    seq: std::sync::Arc<AtomicU64>,
    clock: SharedClock,
}

impl EventBus {
    pub fn new(clock: SharedClock) -> Self {
        let (tx, _) = broadcast::channel(2048);
        Self {
            tx,
            seq: std::sync::Arc::new(AtomicU64::new(0)),
            clock,
        }
    }

    pub fn publish(&self, audience: Audience, event: EngineEvent) {
        let env = EventEnvelope {
            seq: self.seq.fetch_add(1, Ordering::Relaxed) + 1,
            at: self.clock.now(),
            audience,
            event,
        };
        tracing::trace!(event = env.event.name(), seq = env.seq, "event");
        // No subscribers is fine: events are fire-and-forget.
        let _ = self.tx.send(env);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.tx.subscribe()
    }

    pub fn last_seq(&self) -> u64 {
        self.seq.load(Ordering::Relaxed)
    }
}
