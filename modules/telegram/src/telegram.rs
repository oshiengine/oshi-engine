//! Minimal Telegram Bot API client: only the calls this module needs.

use std::time::Duration;

use anyhow::{Context, bail};
use serde::Deserialize;
use serde_json::json;

pub struct Bot {
    http: reqwest::Client,
    base: String,
}

#[derive(Debug, Deserialize)]
struct ApiResponse<T> {
    ok: bool,
    result: Option<T>,
    description: Option<String>,
    parameters: Option<ResponseParameters>,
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

#[derive(Debug, Deserialize)]
pub struct Sticker {
    pub emoji: Option<String>,
}

/// Only the presence of a photo matters for now; downloading it for
/// image understanding is on the roadmap.
#[derive(Debug, Deserialize)]
pub struct PhotoSize {}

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
    pub reply_to_message: Option<Box<Message>>,
}

#[derive(Debug, Deserialize)]
pub struct Update {
    pub update_id: i64,
    pub message: Option<Message>,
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
        })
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
            let parsed: ApiResponse<T> = resp
                .json()
                .await
                .with_context(|| format!("{method}: bad response"))?;
            if parsed.ok {
                return parsed.result.context("missing result");
            }
            // Rate limited: Telegram says how long to wait.
            if let Some(wait) = parsed.parameters.and_then(|p| p.retry_after) {
                tokio::time::sleep(Duration::from_secs(wait.min(60))).await;
                continue;
            }
            bail!("{method}: {}", parsed.description.unwrap_or_default());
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
            body["reply_parameters"] =
                json!({ "message_id": r, "allow_sending_without_reply": true });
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
}
