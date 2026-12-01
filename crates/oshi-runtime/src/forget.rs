//! Deleting a chat or a person: the messages, what she remembers from
//! them, and the waiting work and saved state that would bring them back.
//!
//! A person's group chats stay, but their messages there are deleted, so
//! nothing they said reaches memory later. Her replies stay.

use oshi_core::ids::{ChatId, UserId};
use oshi_core::{Error, Result};
use oshi_store::{chats, forget};
use serde::Serialize;

use crate::Engine;

/// What a deletion removed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Removed {
    pub chats: usize,
    pub messages: usize,
    pub memories: usize,
    pub files: usize,
}

impl Engine {
    /// Deletes one chat with its messages, the memories written from it
    /// and the files sent only there.
    pub async fn delete_chat(&self, id: ChatId) -> Result<Removed> {
        self.inner
            .db
            .call(move |c| chats::get(c, &id))
            .await?
            .ok_or_else(|| Error::not_found(format!("chat {id}")))?;
        self.delete_all(vec![id], None).await
    }

    /// Deletes a person: their chats with her, their messages in group
    /// chats, the memories, profile notes and opinions about them, and the
    /// user with their accounts, keys and logins.
    pub async fn delete_user(&self, id: UserId) -> Result<Removed> {
        let chats = self
            .inner
            .db
            .call(move |c| forget::chats_of(c, &id))
            .await?;
        self.delete_all(chats, Some(id)).await
    }

    async fn delete_all(&self, chats: Vec<ChatId>, user: Option<UserId>) -> Result<Removed> {
        // Stop work first, so nothing writes the rows back.
        let jobs = self.inner.scheduler.drop_for(&chats, user.as_ref());
        if let Ok(mut s) = self.inner.sessions.lock() {
            s.retain(|id, _| !chats.contains(id));
            if let Some(u) = user {
                for session in s.values_mut() {
                    session.context.retain(|m| m.user_id != Some(u));
                }
            }
        }
        if let Ok(mut p) = self.inner.media.processing.lock() {
            p.retain(|id, _| !chats.contains(id));
        }
        let mut keys = self.forget_novel(&chats, user);
        for c in &chats {
            keys.push(crate::background::consolidated_key(c));
            keys.push(crate::window::check_back_key(c));
        }
        if let Some(u) = &user {
            keys.push(crate::life::initiative_key(u));
            keys.push(crate::whereabouts::whereabouts_key(u));
        }

        // Plans made with them go; the rest only lose the link.
        if let Some(u) = user {
            let n = self
                .inner
                .db
                .call(move |c| oshi_store::activities::delete_joined_by(c, &u))
                .await?;
            if n > 0 {
                tracing::info!(n, "activities with a deleted person removed");
            }
        }
        let gone = chats.clone();
        let f = self
            .inner
            .db
            .call(move |c| forget::forget(c, &gone, user.as_ref(), &keys))
            .await?;
        self.inner.long.unindex(&f.memories);
        for id in &f.media {
            match std::fs::remove_file(self.inner.paths.media_file(id)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => tracing::warn!(media = %id, error = %e, "could not remove media file"),
            }
        }
        if let Some(u) = user {
            self.forget_presence(u).await;
            self.forget_places(u);
            self.inner.profiles.delete(&u)?;
            if let Ok(mut l) = self.inner.stances.lock() {
                let theirs: Vec<_> = l
                    .entries()
                    .iter()
                    .filter(|s| s.user_id == Some(u))
                    .map(|s| s.id)
                    .collect();
                for s in &theirs {
                    l.remove(*s);
                }
                if !theirs.is_empty() {
                    l.save()?;
                }
            }
        }
        if let Err(e) = self.load_activities().await {
            tracing::warn!(error = %e, "could not reload activities");
        }
        let removed = Removed {
            chats: f.chats,
            messages: f.messages,
            memories: f.memories.len(),
            files: f.media.len(),
        };
        tracing::info!(
            chats = removed.chats,
            messages = removed.messages,
            memories = removed.memories,
            files = removed.files,
            jobs,
            user = %user.map(|u| u.to_string()).unwrap_or_default(),
            "deleted"
        );
        Ok(removed)
    }
}
