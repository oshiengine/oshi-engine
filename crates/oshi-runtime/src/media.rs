//! Files sent to her and by her.
//!
//! Bytes live in `<data>/media/<id>`, metadata in the `media` table.
//! Uploads are checked by content: the stored type comes from the file's
//! magic bytes, not from what the client claimed. Inbound photos are
//! described by the vision model and voice messages transcribed; she reads
//! that text as what she perceives. Her album holds photos of her own she
//! can send; album files are pinned and never pruned.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};
use oshi_core::feature;
use oshi_core::ids::{ChatId, MediaId, MessageId, UserId};
use oshi_core::message::{Attachment, AttachmentKind};
use oshi_core::module::capability;
use oshi_core::platform::Platform;
use oshi_core::text::truncate_chars;
use oshi_core::tool::ToolSpec;
use oshi_core::{Error, Result};
use oshi_store::media::{self, AlbumEntry, MediaOwner, MediaRecord};
use oshi_store::users;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::Engine;
use crate::inbound::Sender;

/// Images above this size are not sent to the vision model.
const MAX_VISION_BYTES: usize = 12 << 20;
const MAX_DESCRIPTION_CHARS: usize = 600;
const MAX_TRANSCRIPT_CHARS: usize = 4000;
/// Album entries offered to her in the `send_photo` tool.
pub(crate) const MAX_ALBUM_IN_TOOL: usize = 40;

/// Files one person may upload in a day.
const USER_FILES_PER_DAY: u64 = 100;

/// A platform account: platform and the sender id there.
pub(crate) type Account = (Platform, String);

/// Runtime state for attachments and account linking.
#[derive(Default)]
pub(crate) struct MediaState {
    /// Chats with attachments still being described; their reply waits.
    pub processing: Mutex<HashMap<ChatId, usize>>,
    /// Failed link attempts per platform account.
    pub link_failures: Mutex<HashMap<Account, Vec<DateTime<Utc>>>>,
    /// Accounts asked to confirm a link: code hash and until when.
    pub link_pending: Mutex<HashMap<Account, (String, DateTime<Utc>)>>,
}

/// What the modules serving a platform can deliver besides text.
#[derive(Debug, Clone, Default)]
pub struct PlatformCaps {
    pub capabilities: BTreeSet<String>,
    /// Sticker emoji, in the order the modules listed them.
    pub stickers: Vec<String>,
}

impl PlatformCaps {
    pub fn has(&self, cap: &str) -> bool {
        self.capabilities.contains(cap)
    }

    pub fn can_send_stickers(&self) -> bool {
        self.has(capability::STICKERS) && !self.stickers.is_empty()
    }

    pub fn can_send_photos(&self) -> bool {
        self.has(capability::PHOTOS)
    }
}

/// A plain `audio/x` or `video/x` type: lowercase, one token, no
/// parameters, no commas (browsers read `a/b,text/html` as HTML).
pub fn plain_av_mime(m: &str) -> bool {
    let Some((top, sub)) = m.split_once('/') else {
        return false;
    };
    matches!(top, "audio" | "video")
        && (1..=64).contains(&sub.len())
        && sub.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && sub
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '+' | '-'))
}

/// Types the engine itself gives files; anything else on a stored row is
/// served as `application/octet-stream`.
pub fn servable_mime(m: &str) -> bool {
    matches!(
        m,
        "image/jpeg"
            | "image/png"
            | "image/gif"
            | "image/webp"
            | "image/bmp"
            | "image/heic"
            | "image/heif"
            | "image/avif"
            | "application/pdf"
            | "application/octet-stream"
    ) || plain_av_mime(m)
}

/// Mime type of a file from its first bytes. `declared` only picks between
/// readings of ambiguous containers (mp4, webm). Files that cannot be
/// recognised are `application/octet-stream`, except audio and video the
/// client named with a plain type, which keep it.
pub fn sniff_mime(bytes: &[u8], declared: Option<&str>) -> String {
    let declared = declared
        .and_then(|d| d.split(';').next())
        .map(|d| d.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let audio = declared.starts_with("audio/");
    let at = |i: usize, sig: &[u8]| bytes.get(i..i + sig.len()) == Some(sig);
    let found = if at(0, &[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if at(0, b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if at(0, b"GIF87a") || at(0, b"GIF89a") {
        "image/gif"
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        "image/webp"
    } else if at(0, b"RIFF") && at(8, b"WAVE") {
        "audio/wav"
    } else if at(0, b"BM") && bytes.len() > 26 && at(6, &[0, 0, 0, 0]) {
        "image/bmp"
    } else if at(4, b"ftyp") {
        let brand = bytes.get(8..12).unwrap_or_default();
        match brand {
            b"heic" | b"heix" | b"hevc" | b"heim" | b"heis" => "image/heic",
            b"mif1" | b"msf1" => "image/heif",
            b"avif" | b"avis" => "image/avif",
            b"M4A " | b"M4B " => "audio/mp4",
            b"qt  " => "video/quicktime",
            _ if audio => "audio/mp4",
            _ => "video/mp4",
        }
    } else if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) {
        if audio { "audio/webm" } else { "video/webm" }
    } else if at(0, b"OggS") {
        "audio/ogg"
    } else if at(0, b"fLaC") {
        "audio/flac"
    } else if at(0, b"#!AMR") {
        "audio/amr"
    } else if at(0, b"ID3") || (bytes.len() > 2 && bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0) {
        if declared == "audio/aac" {
            "audio/aac"
        } else {
            "audio/mpeg"
        }
    } else if at(0, b"%PDF-") {
        "application/pdf"
    } else if plain_av_mime(&declared) {
        return declared;
    } else {
        "application/octet-stream"
    };
    found.to_string()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A file name safe to keep: no path, printable, at most 120 characters.
fn clean_name(name: Option<&str>) -> Option<String> {
    let n = name?.rsplit(['/', '\\']).next()?.trim();
    let n: String = n.chars().filter(|c| !c.is_control()).take(120).collect();
    (!n.is_empty()).then_some(n)
}

/// One line of perceived text: sanitized, flattened, without brackets
/// that would end the `[photo: ...]` marker early.
fn perceived(text: &str, max: usize) -> Option<String> {
    let t = oshi_memory::sanitize::clean(text);
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = t.replace('[', "(").replace(']', ")");
    let t = truncate_chars(t.trim(), max);
    (!t.is_empty()).then_some(t)
}

fn is_voice(a: &Attachment) -> bool {
    a.mime
        .as_deref()
        .is_some_and(|m| m.starts_with("audio/ogg"))
        || a.name
            .as_deref()
            .is_some_and(|n| n.to_ascii_lowercase().starts_with("voice"))
}

/// What she reads for one attachment, e.g. `[photo: a cat on a sofa]`.
pub(crate) fn attachment_line(a: &Attachment, seen: Option<&str>) -> String {
    match a.kind {
        AttachmentKind::Image => match seen {
            Some(d) => format!("[photo: {d}]"),
            None => "[photo]".into(),
        },
        AttachmentKind::Audio => {
            let mut head = if is_voice(a) {
                "voice message".to_string()
            } else {
                match clean_name(a.name.as_deref()) {
                    Some(n) => format!("audio {n}"),
                    None => "audio".into(),
                }
            };
            // Modules put the length in the description, e.g. "12 s".
            if let Some(d) =
                a.description.as_deref().map(str::trim).filter(|d| {
                    !d.is_empty() && d.len() <= 16 && d.chars().any(|c| c.is_ascii_digit())
                })
            {
                head.push_str(", ");
                head.push_str(d);
            }
            match seen {
                Some(t) => format!("[{head}] {t}"),
                None => format!("[{head}]"),
            }
        }
        AttachmentKind::Video => "[video]".into(),
        AttachmentKind::Sticker => match a.name.as_deref().map(str::trim).filter(|e| !e.is_empty())
        {
            Some(e) => format!("[sticker {e}]"),
            None => "[sticker]".into(),
        },
        AttachmentKind::File => match clean_name(a.name.as_deref()) {
            Some(n) => format!("[file: {n}]"),
            None => "[file]".into(),
        },
    }
}

/// Message text as stored: one line per attachment, then the caption.
pub(crate) fn render_content(text: &str, atts: &[Attachment], seen: &[Option<String>]) -> String {
    let mut lines: Vec<String> = atts
        .iter()
        .enumerate()
        .map(|(i, a)| attachment_line(a, seen.get(i).and_then(|s| s.as_deref())))
        .collect();
    let text = text.trim();
    if !text.is_empty() {
        lines.push(text.to_string());
    }
    lines.join("\n")
}

/// Attachment metadata kept in the message `meta`, for UIs.
pub(crate) fn attachments_meta(atts: &[Attachment], seen: &[Option<String>]) -> Value {
    Value::Array(
        atts.iter()
            .enumerate()
            .map(|(i, a)| {
                let mut o = json!({
                    "kind": a.kind,
                    "media_id": a.media_id,
                    "mime": a.mime,
                    "name": a.name,
                    "description": a.description,
                });
                if let Some(s) = seen.get(i).and_then(|s| s.as_deref()) {
                    let key = if a.kind == AttachmentKind::Audio {
                        "transcript"
                    } else {
                        "description"
                    };
                    o[key] = json!(s);
                }
                o
            })
            .collect(),
    )
}

impl Engine {
    /// Largest upload accepted, from `media.max_upload_mb`.
    pub fn max_upload_bytes(&self) -> u64 {
        self.config().media.max_upload_mb.max(1) << 20
    }

    /// Stores an uploaded file. The type is taken from its content.
    pub async fn store_media(
        &self,
        bytes: Vec<u8>,
        declared_mime: Option<&str>,
        name: Option<&str>,
        owner: MediaOwner,
        module_id: Option<String>,
        user_id: Option<UserId>,
    ) -> Result<MediaRecord> {
        if bytes.is_empty() {
            return Err(Error::invalid("empty file"));
        }
        let max = self.max_upload_bytes();
        if bytes.len() as u64 > max {
            return Err(Error::invalid(format!(
                "file is larger than {} MB",
                max >> 20
            )));
        }
        if owner == MediaOwner::User
            && let Some(user) = user_id
        {
            self.user_may_upload(user, bytes.len() as u64).await?;
        }
        let rec = MediaRecord {
            id: MediaId::new(),
            mime: sniff_mime(&bytes, declared_mime),
            size: bytes.len() as u64,
            name: clean_name(name),
            sha256: sha256_hex(&bytes),
            owner,
            module_id,
            user_id,
            chat_id: None,
            pinned: false,
            created_at: self.now(),
        };
        let path = self.inner.paths.media_file(&rec.id);
        tokio::task::spawn_blocking(move || oshi_core::paths::write_atomic(&path, &bytes))
            .await
            .map_err(|e| Error::internal(format!("media write task: {e}")))??;
        let row = rec.clone();
        if let Err(e) = self.inner.db.call(move |c| media::insert(c, &row)).await {
            let _ = std::fs::remove_file(self.inner.paths.media_file(&rec.id));
            return Err(e);
        }
        Ok(rec)
    }

    /// People upload only with the attachments feature on, while a chat
    /// client takes files, and within a daily share: 100 files and ten
    /// full-size files' worth of bytes.
    async fn user_may_upload(&self, user: UserId, size: u64) -> Result<()> {
        let u = self
            .inner
            .db
            .call(move |c| users::get(c, &user))
            .await?
            .ok_or_else(|| Error::not_found(format!("user {user}")))?;
        if !u.enabled || !self.feature_enabled(&u, feature::ATTACHMENTS) {
            return Err(Error::forbidden("files are turned off for this account"));
        }
        let takes_files = self.ui_platforms().values().flatten().any(|p| {
            let caps = self.platform_caps(p);
            caps.has(capability::PHOTOS) || caps.has(capability::AUDIO_IN)
        });
        if !takes_files {
            return Err(Error::forbidden("no chat here takes files"));
        }
        let since = self.now() - Duration::days(1);
        let (files, bytes) = self
            .inner
            .db
            .call(move |c| media::uploads_since(c, &user, since))
            .await?;
        if files >= USER_FILES_PER_DAY || bytes + size > self.max_upload_bytes() * 10 {
            return Err(Error::rate_limited(
                "too many files today, try again tomorrow",
            ));
        }
        Ok(())
    }

    pub async fn media(&self, id: MediaId) -> Result<Option<MediaRecord>> {
        self.inner.db.call(move |c| media::get(c, &id)).await
    }

    pub async fn media_bytes(&self, id: &MediaId) -> Result<Vec<u8>> {
        match tokio::fs::read(self.inner.paths.media_file(id)).await {
            Ok(b) => Ok(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(Error::not_found(format!("media {id}")))
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Whether a user-bound key may download a file: they uploaded it, or it
    /// was sent in one of their chats.
    pub async fn user_can_read_media(&self, id: MediaId, user: UserId) -> Result<bool> {
        self.inner
            .db
            .call(move |c| media::user_can_read(c, &id, &user))
            .await
    }

    /// Removes files older than `media.retention_days`. Pinned and album
    /// files stay. Returns how many were removed.
    pub async fn prune_media(&self) -> Result<usize> {
        let days = self.config().media.retention_days;
        if days == 0 {
            return Ok(0);
        }
        let before = self.now() - Duration::days(days.min(36_500) as i64);
        let ids = self
            .inner
            .db
            .call(move |c| media::expired(c, before))
            .await?;
        let mut n = 0;
        for id in ids {
            match std::fs::remove_file(self.inner.paths.media_file(&id)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    tracing::warn!(media = %id, error = %e, "could not remove media file");
                    continue;
                }
            }
            if self.inner.db.call(move |c| media::delete(c, &id)).await? {
                n += 1;
            }
        }
        if n > 0 {
            tracing::info!(n, days, "removed old media");
        }
        Ok(n)
    }

    /// What the connected modules for `platform` can send.
    pub fn platform_caps(&self, platform: &Platform) -> PlatformCaps {
        let mut caps = PlatformCaps::default();
        if let Ok(m) = self.inner.modules.read() {
            for link in m.values().filter(|l| l.hello.platforms.contains(platform)) {
                caps.capabilities
                    .extend(link.hello.capabilities.iter().cloned());
                for s in &link.hello.stickers {
                    let s = s.trim();
                    if !s.is_empty() && !caps.stickers.iter().any(|x| x == s) {
                        caps.stickers.push(s.to_string());
                    }
                }
            }
        }
        // Browser clients: from the extensions of their UI module.
        if let Ok(m) = self.inner.client_caps.read()
            && let Some((c, stickers)) = m.get(platform.as_str())
        {
            caps.capabilities.extend(c.iter().cloned());
            for s in stickers {
                if !caps.stickers.iter().any(|x| x == s) {
                    caps.stickers.push(s.clone());
                }
            }
        }
        caps
    }

    // ---- album ------------------------------------------------------------

    pub async fn album(&self) -> Result<Vec<AlbumEntry>> {
        self.inner.db.call(|c| media::album(c)).await
    }

    pub async fn album_entry(&self, id: i64) -> Result<Option<AlbumEntry>> {
        self.inner.db.call(move |c| media::album_entry(c, id)).await
    }

    /// Puts an image that is already stored into her album.
    pub async fn album_add(
        &self,
        media_id: MediaId,
        description: &str,
        tags: Vec<String>,
    ) -> Result<AlbumEntry> {
        let description = description.trim().to_string();
        if description.is_empty() {
            return Err(Error::invalid(
                "a description is required: she picks photos by it",
            ));
        }
        let rec = self
            .media(media_id)
            .await?
            .ok_or_else(|| Error::not_found(format!("media {media_id}")))?;
        if !rec.mime.starts_with("image/") {
            return Err(Error::invalid(format!(
                "album photos must be images, this file is {}",
                rec.mime
            )));
        }
        let tags: Vec<String> = tags
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let now = self.now();
        let id = self
            .inner
            .db
            .call(move |c| media::album_add(c, &media_id, &description, &tags, now))
            .await?;
        self.album_entry(id)
            .await?
            .ok_or_else(|| Error::internal("album entry vanished"))
    }

    /// Stores an uploaded image and puts it into her album.
    pub async fn album_upload(
        &self,
        bytes: Vec<u8>,
        declared_mime: Option<&str>,
        name: Option<&str>,
        description: &str,
        tags: Vec<String>,
    ) -> Result<AlbumEntry> {
        if description.trim().is_empty() {
            return Err(Error::invalid(
                "a description is required: she picks photos by it",
            ));
        }
        if !sniff_mime(&bytes, None).starts_with("image/") {
            return Err(Error::invalid("album photos must be images"));
        }
        let rec = self
            .store_media(bytes, declared_mime, name, MediaOwner::Engine, None, None)
            .await?;
        self.album_add(rec.id, description, tags).await
    }

    pub async fn album_update(
        &self,
        id: i64,
        description: Option<String>,
        tags: Option<Vec<String>>,
    ) -> Result<AlbumEntry> {
        if description.as_deref().is_some_and(|d| d.trim().is_empty()) {
            return Err(Error::invalid("the description cannot be empty"));
        }
        let found = self
            .inner
            .db
            .call(move |c| {
                media::album_update(
                    c,
                    id,
                    description.as_deref().map(str::trim),
                    tags.as_deref(),
                )
            })
            .await?;
        if !found {
            return Err(Error::not_found(format!("album photo {id}")));
        }
        self.album_entry(id)
            .await?
            .ok_or_else(|| Error::not_found(format!("album photo {id}")))
    }

    /// Takes a photo out of the album. Its file is unpinned and removed by
    /// retention later, so chats that showed it keep it for a while.
    pub async fn album_remove(&self, id: i64) -> Result<bool> {
        self.inner
            .db
            .call(move |c| media::album_remove(c, id))
            .await
    }

    // ---- inbound attachments ------------------------------------------------

    /// Checks the media ids of inbound attachments: the sender must own the
    /// file and it must not belong to another chat yet. Unusable ids are
    /// dropped; usable ones get the stored type.
    pub(crate) async fn usable_attachments(
        &self,
        sender: &Sender,
        atts: &[Attachment],
    ) -> Vec<Attachment> {
        let mut out = Vec::with_capacity(atts.len());
        for a in atts {
            let mut a = a.clone();
            if let Some(raw) = a.media_id.take()
                && let Ok(id) = raw.parse::<MediaId>()
                && let Ok(Some(rec)) = self.media(id).await
            {
                let owned = match sender {
                    Sender::Module(mid) => {
                        rec.owner == MediaOwner::Module && rec.module_id.as_ref() == Some(mid)
                    }
                    Sender::User(uid) => rec.user_id == Some(*uid),
                    Sender::Admin => true,
                };
                if owned && rec.chat_id.is_none() && !rec.pinned {
                    a.media_id = Some(rec.id.to_string());
                    a.mime = Some(rec.mime.clone());
                    if a.name.is_none() {
                        a.name = rec.name.clone();
                    }
                } else {
                    tracing::debug!(media = %rec.id, "attachment refers to media the sender cannot use");
                }
            }
            out.push(a);
        }
        out
    }

    /// Ties the files of a stored message to its chat and sender.
    pub(crate) async fn claim_media(&self, atts: &[Attachment], user: UserId, chat: ChatId) {
        let ids: Vec<MediaId> = atts
            .iter()
            .filter_map(|a| a.media_id.as_deref()?.parse().ok())
            .collect();
        if ids.is_empty() {
            return;
        }
        let res = self
            .inner
            .db
            .call(move |c| {
                for id in &ids {
                    media::claim(c, id, &user, &chat)?;
                }
                Ok(())
            })
            .await;
        if let Err(e) = res {
            tracing::warn!(error = %e, "could not attach media to its message");
        }
    }

    /// Whether any attachment can be turned into text with the current models.
    pub(crate) fn needs_perception(&self, atts: &[Attachment]) -> bool {
        let llm = self.llm();
        atts.iter().any(|a| {
            a.media_id.is_some()
                && match a.kind {
                    AttachmentKind::Image => llm.vision.is_some(),
                    AttachmentKind::Audio => llm.transcription.is_some(),
                    _ => false,
                }
        })
    }

    /// Describes photos and transcribes voice messages. A failure leaves
    /// that attachment as a plain marker.
    pub(crate) async fn perceive(&self, atts: &[Attachment]) -> Vec<Option<String>> {
        let llm = self.llm();
        let mut out = Vec::with_capacity(atts.len());
        for a in atts {
            let Some(id) = a
                .media_id
                .as_deref()
                .and_then(|m| m.parse::<MediaId>().ok())
            else {
                out.push(None);
                continue;
            };
            let mime = a.mime.clone().unwrap_or_default();
            let res = match (&a.kind, &llm.vision, &llm.transcription) {
                (AttachmentKind::Image, Some(vision), _) => match self.media_bytes(&id).await {
                    Ok(b) if b.len() <= MAX_VISION_BYTES && mime.starts_with("image/") => {
                        let prompt = self.inner.prompts.render("describe_image", &[]);
                        vision
                            .describe_image(&b, &mime, &prompt)
                            .await
                            .map(|t| perceived(&t, MAX_DESCRIPTION_CHARS))
                    }
                    Ok(_) => Ok(None),
                    Err(e) => Err(e),
                },
                (AttachmentKind::Audio, _, Some(stt)) => match self.media_bytes(&id).await {
                    Ok(b) => stt
                        .transcribe(b, &mime, a.name.as_deref())
                        .await
                        .map(|t| perceived(&t, MAX_TRANSCRIPT_CHARS)),
                    Err(e) => Err(e),
                },
                _ => Ok(None),
            };
            match res {
                Ok(t) => out.push(t),
                Err(e) => {
                    tracing::warn!(media = %id, kind = ?a.kind, error = %e, "could not read attachment");
                    out.push(None);
                }
            }
        }
        out
    }

    /// Runs perception for a stored message, rewrites it with what she
    /// perceived, then lets the chat's reply go ahead.
    pub(crate) async fn finish_attachments(&self, job: PendingAttachments) {
        let seen = self.perceive(&job.attachments).await;
        let content = render_content(&job.text, &job.attachments, &seen);
        let mut meta = job.meta.clone();
        meta["attachments"] = attachments_meta(&job.attachments, &seen);
        let (id, c2, m2) = (job.message_id, content.clone(), meta.clone());
        if let Err(e) = self
            .inner
            .db
            .call(move |c| oshi_store::chats::update_message(c, &id, &c2, &m2))
            .await
        {
            tracing::warn!(error = %e, "could not store the attachment text");
        }
        // A session that already read the message gets the new text too.
        if let Ok(mut sessions) = self.inner.sessions.lock()
            && let Some(s) = sessions.get_mut(&job.chat_id)
            && let Some(m) = s.context.iter_mut().find(|m| m.id == job.message_id)
        {
            m.content = content;
            m.meta = meta;
        }
        let last = self
            .inner
            .media
            .processing
            .lock()
            .map(|mut p| {
                let n = p.entry(job.chat_id).or_insert(1);
                *n = n.saturating_sub(1);
                let done = *n == 0;
                if done {
                    p.remove(&job.chat_id);
                }
                done
            })
            .unwrap_or(true);
        if last
            && job.reply
            && let Err(e) = self
                .schedule_reply(job.chat_id, job.user_id, &job.platform, job.message_id)
                .await
        {
            tracing::warn!(error = %e, "could not schedule the reply");
        }
    }

    pub(crate) fn attachments_pending(&self, chat: &ChatId) -> bool {
        self.inner
            .media
            .processing
            .lock()
            .map(|p| p.get(chat).is_some_and(|n| *n > 0))
            .unwrap_or(false)
    }

    pub(crate) fn begin_attachments(&self, chat: ChatId) {
        if let Ok(mut p) = self.inner.media.processing.lock() {
            *p.entry(chat).or_default() += 1;
        }
    }
}

/// A stored message whose attachments are still being read.
pub(crate) struct PendingAttachments {
    pub message_id: MessageId,
    pub chat_id: ChatId,
    pub user_id: UserId,
    pub platform: Platform,
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub meta: Value,
    /// Schedule a reply once done (false for group messages not addressed to her).
    pub reply: bool,
}

// ---- outbound ---------------------------------------------------------------

/// Text stored for one of her messages: the text plus a marker per
/// attachment, e.g. `[sticker 😂]`, so context and memory know about it.
pub(crate) fn outgoing_content(text: &str, atts: &[Attachment]) -> String {
    let mut lines: Vec<String> = Vec::new();
    if !text.trim().is_empty() {
        lines.push(text.trim().to_string());
    }
    for a in atts {
        lines.push(attachment_line(
            a,
            a.description.as_deref().filter(|d| !d.trim().is_empty()),
        ));
    }
    lines.join("\n")
}

/// Pulls `[sticker 😂]` and `[photo: ...]` markers she typed out of her text.
/// She sees them in her earlier messages and sometimes copies them instead
/// of using the tools. Returns the text and the sticker emoji found.
pub(crate) fn strip_markers(text: &str) -> (String, Vec<String>, Vec<String>) {
    let mut stickers = Vec::new();
    let mut photos = Vec::new();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    // `word` followed by the end, a space or a colon.
    let marker = |inner: &str, word: &str| -> Option<String> {
        let head = inner.get(..word.len())?;
        let tail = &inner[word.len()..];
        (head.eq_ignore_ascii_case(word) && (tail.is_empty() || tail.starts_with([' ', ':'])))
            .then(|| tail.trim_start_matches(':').trim().to_string())
    };
    while let Some(start) = rest.find('[') {
        let (before, after) = rest.split_at(start);
        let Some(end) = after.find(']') else {
            break;
        };
        let inner = &after[1..end];
        out.push_str(before);
        if let Some(emoji) = marker(inner, "sticker") {
            if !emoji.is_empty() {
                stickers.push(emoji);
            }
        } else if let Some(desc) = marker(inner, "photo") {
            if !desc.is_empty() {
                photos.push(desc);
            }
        } else {
            out.push_str(&after[..=end]);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    let cleaned = out
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    (cleaned, stickers, photos)
}

/// Emoji without variation selectors, so `❤️` and `❤` match.
fn bare_emoji(e: &str) -> String {
    e.chars()
        .filter(|c| *c != '\u{fe0f}' && *c != '\u{fe0e}')
        .collect()
}

/// The enum of a tool argument, when the tool is offered.
fn offered<'a>(tools: &'a [ToolSpec], tool: &str, arg: &str) -> Option<Vec<&'a str>> {
    let t = tools.iter().find(|t| t.name == tool)?;
    Some(
        t.parameters
            .pointer(&format!("/properties/{arg}/enum"))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default(),
    )
}

fn sticker_choice(tools: &[ToolSpec], emoji: &str) -> Option<String> {
    let options = offered(tools, crate::tools::SEND_STICKER, "emoji")?;
    let want = bare_emoji(emoji.trim());
    options
        .into_iter()
        .find(|o| bare_emoji(o) == want)
        .map(str::to_string)
}

fn sticker(emoji: String) -> Attachment {
    let mut a = Attachment::new(AttachmentKind::Sticker);
    a.name = Some(emoji);
    a
}

fn album_photo(e: &AlbumEntry) -> Attachment {
    let mut a = Attachment::new(AttachmentKind::Image);
    a.media_id = Some(e.media_id.to_string());
    a.mime = Some(e.mime.clone());
    a.description = Some(e.description.clone());
    a
}

/// `send_sticker`: the sticker goes out with her reply.
pub(crate) fn queue_sticker(
    out: &Mutex<Vec<Attachment>>,
    tools: &[ToolSpec],
    emoji: &str,
) -> String {
    let Some(emoji) = sticker_choice(tools, emoji) else {
        return "You do not have a sticker like that.".into();
    };
    let Ok(mut out) = out.lock() else {
        return "That did not work right now.".into();
    };
    if out.iter().any(|a| a.kind == AttachmentKind::Sticker) {
        return "You already picked a sticker for this message.".into();
    }
    out.push(sticker(emoji));
    "Okay, the sticker goes out with your message. Write your message now, or nothing if the sticker says it all.".into()
}

/// `send_photo`: the album photo goes out with her reply.
pub(crate) async fn queue_photo(
    engine: &Engine,
    out: &Mutex<Vec<Attachment>>,
    tools: &[ToolSpec],
    arg: Option<&Value>,
) -> String {
    let id = match arg {
        Some(Value::String(s)) => s.trim().trim_start_matches('#').parse::<i64>().ok(),
        Some(Value::Number(n)) => n.as_i64(),
        _ => None,
    };
    let allowed = offered(tools, crate::tools::SEND_PHOTO, "photo").unwrap_or_default();
    let Some(id) = id.filter(|i| allowed.contains(&i.to_string().as_str())) else {
        return "You do not have that photo.".into();
    };
    let entry = match engine.album_entry(id).await {
        Ok(Some(e)) => e,
        _ => return "You do not have that photo.".into(),
    };
    let Ok(mut out) = out.lock() else {
        return "That did not work right now.".into();
    };
    if out.iter().any(|a| a.kind == AttachmentKind::Image) {
        return "You already picked a photo for this message.".into();
    }
    out.push(album_photo(&entry));
    "Okay, the photo goes out with your message. Write what you want to say with it.".into()
}

/// The attachments of her reply: what the tools queued, plus stickers
/// and album photos she typed as markers, which are taken out of the text.
pub(crate) async fn outgoing_for(
    engine: &Engine,
    queued: &Mutex<Vec<Attachment>>,
    tools: &[ToolSpec],
    text: &str,
) -> (String, Vec<Attachment>) {
    let mut atts = queued
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    let (text, stickers, photos) = strip_markers(text);
    for e in stickers {
        if atts.iter().any(|a| a.kind == AttachmentKind::Sticker) {
            break;
        }
        if let Some(e) = sticker_choice(tools, &e) {
            atts.push(sticker(e));
        }
    }
    if !photos.is_empty()
        && offered(tools, crate::tools::SEND_PHOTO, "photo").is_some()
        && !atts.iter().any(|a| a.kind == AttachmentKind::Image)
        && let Ok(album) = engine.album().await
        && let Some(e) = album.iter().find(|e| {
            photos
                .iter()
                .any(|p| p.eq_ignore_ascii_case(e.description.trim()))
        })
    {
        atts.push(album_photo(e));
    }
    // A photo goes before a sticker, the way the module sends them.
    atts.sort_by_key(|a| a.kind != AttachmentKind::Image);
    (text, atts)
}

impl Engine {
    /// Files she sent in a chat become readable for that chat's user.
    pub(crate) async fn note_media_uses(&self, atts: &[Attachment], chat: ChatId) {
        let ids: Vec<MediaId> = atts
            .iter()
            .filter_map(|a| a.media_id.as_deref()?.parse().ok())
            .collect();
        if ids.is_empty() {
            return;
        }
        let res = self
            .inner
            .db
            .call(move |c| {
                for id in &ids {
                    media::add_use(c, id, &chat)?;
                }
                Ok(())
            })
            .await;
        if let Err(e) = res {
            tracing::warn!(error = %e, "could not record where a photo was sent");
        }
    }
}
