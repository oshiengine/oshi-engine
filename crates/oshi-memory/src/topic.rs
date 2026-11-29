//! Topic shift detection for one chat session.
//!
//! Keeps a running centroid of the embeddings of meaningful user messages.
//! When the average of the latest `window` messages drifts below the
//! threshold from the centroid of what came before, the topic changed and
//! the session should be compacted. Very short messages ("ok", "lol") are
//! ignored because their embeddings carry little meaning.

use std::collections::VecDeque;

use oshi_core::text::{cosine, words};

#[derive(Debug, Clone)]
pub struct TopicTracker {
    window: usize,
    threshold: f32,
    /// Sum of vectors before the current window.
    base_sum: Option<Vec<f32>>,
    base_count: usize,
    recent: VecDeque<Vec<f32>>,
}

/// Minimum words for a message to count towards the topic.
const MIN_WORDS: usize = 4;
/// Messages needed in the base before shifts are reported.
const MIN_BASE: usize = 3;

impl TopicTracker {
    pub fn new(window: usize, threshold: f32) -> Self {
        Self {
            window: window.max(1),
            threshold,
            base_sum: None,
            base_count: 0,
            recent: VecDeque::new(),
        }
    }

    pub fn counts(text: &str) -> bool {
        words(text).len() >= MIN_WORDS
    }

    /// Feeds one user message embedding. Returns the drift similarity when a
    /// topic shift is detected.
    pub fn observe(&mut self, vec: Vec<f32>) -> Option<f32> {
        self.recent.push_back(vec);
        if self.recent.len() > self.window
            && let Some(old) = self.recent.pop_front()
        {
            self.add_to_base(old);
        }
        if self.base_count < MIN_BASE || self.recent.len() < self.window {
            return None;
        }
        let base = self.base_sum.as_ref()?;
        let dims = base.len();
        let mut avg = vec![0.0f32; dims];
        for v in &self.recent {
            if v.len() != dims {
                return None;
            }
            for (a, x) in avg.iter_mut().zip(v) {
                *a += x;
            }
        }
        let sim = cosine(base, &avg);
        (sim < self.threshold).then_some(sim)
    }

    /// Starts a new topic from the current window (after a compaction).
    pub fn reset_to_recent(&mut self) {
        self.base_sum = None;
        self.base_count = 0;
        let recent: Vec<Vec<f32>> = self.recent.drain(..).collect();
        for v in recent {
            self.add_to_base(v);
        }
    }

    fn add_to_base(&mut self, v: Vec<f32>) {
        match &mut self.base_sum {
            Some(sum) if sum.len() == v.len() => {
                for (s, x) in sum.iter_mut().zip(&v) {
                    *s += x;
                }
            }
            // A vector from a different embedding model is skipped.
            Some(_) => return,
            None => self.base_sum = Some(v),
        }
        self.base_count += 1;
    }

    pub fn clear(&mut self) {
        self.base_sum = None;
        self.base_count = 0;
        self.recent.clear();
    }
}
