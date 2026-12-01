//! Minimal Telegram Bot API client: only the calls this module needs.

use std::time::Duration;

use anyhow::{Context, bail};
use oshi_module_sdk::reason;
use serde::Deserialize;
use serde_json::json;

/// Bots can download files up to 20 MB.
pub const MAX_DOWNLOAD: u64 = 20 << 20;

pub struct Bot {
    http: reqwest::Client,
    base: String,
    file_base: String,
}

#[derive(Debug, Deserialize)]
struct ApiResponse<T> {
    ok: bool,
    result: Option<T>,
    error_code: Option<i64>,
    description: Option<String>,
    parameters: Option<ResponseParameters>,
}

/// An error answer from the Bot API, with its HTTP-like code.
#[derive(Debug)]
pub struct ApiError {
    pub method: String,
    pub code: Option<i64>,
    pub description: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.method, self.description)
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    /// Why the bot cannot work, as a reason code the engine shows. 409 means
    /// another getUpdates caller or a webhook took the updates; 401 a token
    /// Telegram no longer accepts.
    pub fn reason(&self) -> Option<&'static str> {
        match self.code {
            Some(409) if self.description.to_lowercase().contains("webhook") => {
                Some(reason::WEBHOOK_SET)
            }
            Some(409) => Some(reason::TOKEN_CONFLICT),
            Some(401) => Some(reason::AUTH_FAILED),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ResponseParameters {
    retry_after: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct User {
    pub id: i64,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub first_name: String,
    pub last_name: Option<String>,
    pub username: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Chat {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Sticker {
    pub file_id: String,
    pub emoji: Option<String>,
    pub set_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StickerSet {
    pub name: String,
    #[serde(default)]
    pub stickers: Vec<Sticker>,
}

#[derive(Debug, Deserialize)]
pub struct PhotoSize {
    pub file_id: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    pub file_size: Option<u64>,
}

/// Voice notes, audio files, videos, video notes and documents share these fields.
#[derive(Debug, Deserialize)]
pub struct FileRef {
    pub file_id: String,
    pub file_size: Option<u64>,
    pub mime_type: Option<String>,
    pub file_name: Option<String>,
    pub duration: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct Message {
    pub message_id: i64,
    pub from: Option<User>,
    pub chat: Chat,
    pub date: i64,
    pub text: Option<String>,
    pub caption: Option<String>,
    pub photo: Option<Vec<PhotoSize>>,
    pub sticker: Option<Sticker>,
    pub voice: Option<FileRef>,
    pub audio: Option<FileRef>,
    pub video: Option<FileRef>,
    pub video_note: Option<FileRef>,
    pub document: Option<FileRef>,
    pub reply_to_message: Option<Box<Message>>,
}

#[derive(Debug, Deserialize)]
pub struct Update {
    pub update_id: i64,
    pub message: Option<Message>,
}

#[derive(Debug, Deserialize)]
struct File {
    file_path: Option<String>,
    file_size: Option<u64>,
}

impl Bot {
    pub fn new(token: &str) -> anyhow::Result<Self> {
        let token = token.trim();
        if token.is_empty() {
            bail!("bot token is empty");
        }
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(70))
                .build()
                .context("http client")?,
            base: format!("https://api.telegram.org/bot{token}"),
            file_base: format!("https://api.telegram.org/file/bot{token}"),
        })
    }

    async fn parse<T: for<'de> Deserialize<'de>>(
        method: &str,
        resp: reqwest::Response,
    ) -> anyhow::Result<Result<T, Option<u64>>> {
        let parsed: ApiResponse<T> = resp
            .json()
            .await
            .with_context(|| format!("{method}: bad response"))?;
        if parsed.ok {
            return Ok(Ok(parsed.result.context("missing result")?));
        }
        // Rate limited: Telegram says how long to wait.
        if let Some(wait) = parsed.parameters.and_then(|p| p.retry_after) {
            return Ok(Err(Some(wait)));
        }
        Err(ApiError {
            method: method.to_string(),
            code: parsed.error_code,
            description: parsed.description.unwrap_or_default(),
        }
        .into())
    }

    async fn call<T: for<'de> Deserialize<'de>>(
        &self,
        method: &str,
        body: serde_json::Value,
    ) -> anyhow::Result<T> {
        for _ in 0..3 {
            let resp = self
                .http
                .post(format!("{}/{method}", self.base))
                .json(&body)
                .send()
                .await
                .with_context(|| format!("{method}: request failed"))?;
            match Self::parse(method, resp).await? {
                Ok(v) => return Ok(v),
                Err(wait) => {
                    tokio::time::sleep(Duration::from_secs(wait.unwrap_or(1).min(60))).await
                }
            }
        }
        bail!("{method}: rate limited too many times")
    }

    pub async fn get_me(&self) -> anyhow::Result<User> {
        self.call("getMe", json!({})).await
    }

    pub async fn get_updates(&self, offset: i64, timeout_secs: u64) -> anyhow::Result<Vec<Update>> {
        self.call(
            "getUpdates",
            json!({ "offset": offset, "timeout": timeout_secs, "allowed_updates": ["message"] }),
        )
        .await
    }

    pub async fn send_message(
        &self,
        chat_id: i64,
        text: &str,
        reply_to: Option<i64>,
    ) -> anyhow::Result<Message> {
        let mut body = json!({ "chat_id": chat_id, "text": text });
        if let Some(r) = reply_to {
            body["reply_parameters"] = reply(r);
        }
        self.call("sendMessage", body).await
    }

    pub async fn send_chat_action(&self, chat_id: i64, action: &str) -> anyhow::Result<bool> {
        self.call(
            "sendChatAction",
            json!({ "chat_id": chat_id, "action": action }),
        )
        .await
    }

    pub async fn send_sticker(
        &self,
        chat_id: i64,
        file_id: &str,
        reply_to: Option<i64>,
    ) -> anyhow::Result<Message> {
        let mut body = json!({ "chat_id": chat_id, "sticker": file_id });
        if let Some(r) = reply_to {
            body["reply_parameters"] = reply(r);
        }
        self.call("sendSticker", body).await
    }

    /// Sets the command menu of private chats, as `(command, description)`.
    pub async fn set_my_commands(&self, commands: &[(String, String)]) -> anyhow::Result<bool> {
        let list: Vec<_> = commands
            .iter()
            .map(|(c, d)| json!({ "command": c, "description": d }))
            .collect();
        self.call(
            "setMyCommands",
            json!({ "commands": list, "scope": { "type": "all_private_chats" } }),
        )
        .await
    }

    pub async fn get_sticker_set(&self, name: &str) -> anyhow::Result<StickerSet> {
        self.call("getStickerSet", json!({ "name": name })).await
    }

    /// Uploads a photo with an optional caption.
    pub async fn send_photo(
        &self,
        chat_id: i64,
        bytes: Vec<u8>,
        mime: &str,
        caption: Option<&str>,
        reply_to: Option<i64>,
    ) -> anyhow::Result<Message> {
        let ext = match mime {
            "image/png" => "png",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => "jpg",
        };
        for _ in 0..3 {
            let part = reqwest::multipart::Part::bytes(bytes.clone())
                .file_name(format!("photo.{ext}"))
                .mime_str(mime)
                .context("photo mime type")?;
            let mut form = reqwest::multipart::Form::new()
                .text("chat_id", chat_id.to_string())
                .part("photo", part);
            if let Some(c) = caption.filter(|c| !c.trim().is_empty()) {
                form = form.text("caption", c.to_string());
            }
            if let Some(r) = reply_to {
                form = form.text("reply_parameters", reply(r).to_string());
            }
            let resp = self
                .http
                .post(format!("{}/sendPhoto", self.base))
                .multipart(form)
                .send()
                .await
                .context("sendPhoto: request failed")?;
            match Self::parse("sendPhoto", resp).await? {
                Ok(v) => return Ok(v),
                Err(wait) => {
                    tokio::time::sleep(Duration::from_secs(wait.unwrap_or(1).min(60))).await
                }
            }
        }
        bail!("sendPhoto: rate limited too many times")
    }

    /// Downloads a file by id. Files over the bot limit are refused.
    pub async fn download(&self, file_id: &str) -> anyhow::Result<Vec<u8>> {
        let file: File = self.call("getFile", json!({ "file_id": file_id })).await?;
        if file.file_size.is_some_and(|s| s > MAX_DOWNLOAD) {
            bail!("file is larger than 20 MB");
        }
        let path = file.file_path.context("getFile: no file_path")?;
        let resp = self
            .http
            .get(format!("{}/{path}", self.file_base))
            .send()
            .await
            .context("file download failed")?;
        if !resp.status().is_success() {
            bail!("file download: {}", resp.status());
        }
        let bytes = resp.bytes().await.context("file download failed")?;
        if bytes.len() as u64 > MAX_DOWNLOAD {
            bail!("file is larger than 20 MB");
        }
        Ok(bytes.to_vec())
    }
}

fn reply(message_id: i64) -> serde_json::Value {
    json!({ "message_id": message_id, "allow_sending_without_reply": true })
}
