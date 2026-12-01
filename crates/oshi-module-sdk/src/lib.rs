//! Client library for Oshi Engine modules.
//!
//! A module is a separate process started by the engine's supervisor. It
//! gets the API address and its own module key through environment
//! variables, says hello, then:
//!
//! - forwards platform messages with [`ModuleClient::send`];
//! - says when its service refuses it with [`ModuleClient::report_health`];
//! - on platforms with presence, says who is online with
//!   [`ModuleClient::report_user_presence`];
//! - receives events (`message_outbound`, `typing`, `presence`,
//!   `tool_invoke`, ...) through [`ModuleClient::run`].
//!
//! ```no_run
//! # async fn demo() -> anyhow::Result<()> {
//! use oshi_module_sdk::{ModuleClient, ModuleHello};
//! let client = ModuleClient::from_env()?;
//! let hello = ModuleHello { module_id: client.module_id().into(), version: "0.1.0".into(),
//!     platforms: vec!["example".into()], tools: vec![], features: vec![],
//!     capabilities: vec![], stickers: vec![], link_url: None };
//! client.run(hello, |event| async move { println!("{event:?}"); }).await;
//! # Ok(()) }
//! ```

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use oshi_core::command::CommandInfo;
use oshi_core::event::EventEnvelope;
use oshi_core::message::{InboundMessage, MediaInfo, Receipt};
use oshi_core::tool::ToolResult;
use serde::de::DeserializeOwned;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

pub use oshi_core;
pub use oshi_core::module::{ModuleHealth, ModuleHello, ModuleTool, capability, reason};
pub use oshi_core::presence::{PresenceReport, UserState};

#[derive(Debug, thiserror::Error)]
pub enum SdkError {
    #[error("missing environment variable {0}")]
    Env(&'static str),
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    #[error("engine returned {status}: {body}")]
    Api { status: u16, body: String },
    #[error("websocket: {0}")]
    Ws(String),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, SdkError>;

#[derive(Clone)]
pub struct ModuleClient {
    http: reqwest::Client,
    base: String,
    token: String,
    module_id: String,
    /// Last health report, sent again after each reconnect.
    health: Arc<Mutex<Option<ModuleHealth>>>,
}

impl ModuleClient {
    pub fn new(
        base: impl Into<String>,
        token: impl Into<String>,
        module_id: impl Into<String>,
    ) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
            base: base.into().trim_end_matches('/').to_string(),
            token: token.into(),
            module_id: module_id.into(),
            health: Arc::new(Mutex::new(None)),
        }
    }

    /// Reads `OSHI_API_URL`, `OSHI_API_KEY` and `OSHI_MODULE_ID`.
    pub fn from_env() -> Result<Self> {
        use oshi_core::module::env;
        let get = |k: &'static str| std::env::var(k).map_err(|_| SdkError::Env(k));
        Ok(Self::new(
            get(env::API_URL)?,
            get(env::API_KEY)?,
            get(env::MODULE_ID)?,
        ))
    }

    pub fn module_id(&self) -> &str {
        &self.module_id
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    async fn check(resp: reqwest::Response) -> Result<reqwest::Response> {
        if resp.status().is_success() {
            return Ok(resp);
        }
        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        Err(SdkError::Api { status, body })
    }

    async fn post<B: serde::Serialize>(&self, path: &str, body: &B) -> Result<reqwest::Response> {
        let resp = self
            .http
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .await?;
        Self::check(resp).await
    }

    async fn get(&self, path: &str) -> Result<reqwest::Response> {
        let resp = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await?;
        Self::check(resp).await
    }

    /// Registers platforms, tools and features with the engine.
    pub async fn hello(&self, hello: &ModuleHello) -> Result<()> {
        self.post("/v1/modules/hello", hello).await?;
        Ok(())
    }

    /// Tells the engine whether the service behind the module works, e.g.
    /// `ModuleHealth::failing(reason::TOKEN_CONFLICT, "...")`, then
    /// `ModuleHealth::ok()` once it works again. The last report is kept
    /// and sent again after every reconnect, so it also reaches an engine
    /// that restarted or could not be reached the first time.
    pub async fn report_health(&self, health: ModuleHealth) -> Result<()> {
        if let Ok(mut h) = self.health.lock() {
            *h = Some(health.clone());
        }
        self.post("/v1/modules/self/health", &health).await?;
        Ok(())
    }

    /// Tells the engine whether an account on the module's platform is
    /// online, idle or offline, for platforms that show presence (declare
    /// `capability::PRESENCE` in hello). Answers the user the account
    /// belongs to, or `None` for an account nobody owns. Platforms without
    /// a presence API need nothing: people count as online for a few
    /// minutes after they write.
    pub async fn report_user_presence(
        &self,
        platform: &str,
        external_id: &str,
        state: UserState,
        last_active_at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<Option<oshi_core::ids::UserId>> {
        let report = PresenceReport {
            platform: platform.into(),
            external_id: external_id.into(),
            state,
            last_active_at,
        };
        let v: serde_json::Value = self
            .post("/v1/modules/self/presence", &report)
            .await?
            .json()
            .await?;
        Ok(serde_json::from_value(v["user_id"].clone()).unwrap_or(None))
    }

    /// This module's settings as configured by the owner.
    pub async fn settings<T: DeserializeOwned>(&self) -> Result<T> {
        Ok(self.get("/v1/modules/self/settings").await?.json().await?)
    }

    /// Reads the settings until `ready` accepts them. Retries with a pause
    /// that doubles from 1 s up to 30 s while the engine cannot be reached
    /// or `ready` says a needed value is still missing.
    pub async fn wait_for_settings<T: DeserializeOwned>(
        &self,
        mut ready: impl FnMut(&T) -> bool,
    ) -> T {
        let mut delay = Duration::from_secs(1);
        loop {
            match self.settings::<T>().await {
                Ok(s) if ready(&s) => return s,
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "waiting for settings"),
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    }

    /// The commands the engine answers in chats, with descriptions in its
    /// default language, for the platform's command menu.
    pub async fn commands(&self) -> Result<Vec<CommandInfo>> {
        Ok(self.get("/v1/commands").await?.json().await?)
    }

    /// Hands a platform message to the engine.
    pub async fn send(&self, msg: &InboundMessage) -> Result<Receipt> {
        Ok(self.post("/v1/messages", msg).await?.json().await?)
    }

    /// Uploads a file (a photo or voice message from the platform) and
    /// returns its id for `Attachment::media_id`.
    pub async fn upload_media(
        &self,
        bytes: Vec<u8>,
        mime: &str,
        name: Option<&str>,
    ) -> Result<MediaInfo> {
        let mut req = self
            .http
            .post(format!("{}/v1/media", self.base))
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_TYPE, mime)
            .timeout(Duration::from_secs(120))
            .body(bytes);
        if let Some(n) = name {
            req = req.query(&[("name", n)]);
        }
        let resp = Self::check(req.send().await?).await?;
        Ok(resp.json().await?)
    }

    /// Downloads a file the engine attached to an outbound message.
    /// Returns the bytes and the content type.
    pub async fn download_media(&self, id: &str) -> Result<(Vec<u8>, String)> {
        let resp = self
            .http
            .get(format!("{}/v1/media/{id}", self.base))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(120))
            .send()
            .await?;
        let resp = Self::check(resp).await?;
        let mime = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();
        Ok((resp.bytes().await?.to_vec(), mime))
    }

    /// Answers a `tool_invoke` event.
    pub async fn tool_result(&self, result: &ToolResult) -> Result<()> {
        self.post("/v1/tools/results", result).await?;
        Ok(())
    }

    fn ws_url(&self) -> String {
        let base = if let Some(rest) = self.base.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = self.base.strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            self.base.clone()
        };
        format!("{base}/v1/events")
    }

    /// Connects, says hello and calls `handler` for every event. Reconnects
    /// with backoff when the engine restarts. Runs until the process ends.
    pub async fn run<F, Fut>(&self, hello: ModuleHello, handler: F)
    where
        F: Fn(EventEnvelope) -> Fut,
        Fut: Future<Output = ()>,
    {
        let mut backoff = Duration::from_secs(1);
        loop {
            match self.session(&hello, &handler).await {
                Ok(()) => {
                    tracing::info!("event stream closed, reconnecting");
                    backoff = Duration::from_secs(1);
                }
                Err(e) => {
                    tracing::warn!(error = %e, retry_in = ?backoff, "engine connection failed");
                }
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(30));
        }
    }

    async fn session<F, Fut>(&self, hello: &ModuleHello, handler: &F) -> Result<()>
    where
        F: Fn(EventEnvelope) -> Fut,
        Fut: Future<Output = ()>,
    {
        let mut req = self
            .ws_url()
            .into_client_request()
            .map_err(|e| SdkError::Ws(e.to_string()))?;
        let auth = format!("Bearer {}", self.token)
            .parse()
            .map_err(|_| SdkError::Ws("bad token".into()))?;
        req.headers_mut().insert("Authorization", auth);
        let (ws, _) = tokio_tungstenite::connect_async(req)
            .await
            .map_err(|e| SdkError::Ws(e.to_string()))?;
        self.hello(hello).await?;
        tracing::info!(module = %self.module_id, "connected to engine");
        let failing = self
            .health
            .lock()
            .ok()
            .and_then(|h| h.clone())
            .filter(ModuleHealth::is_failing);
        if let Some(h) = failing
            && let Err(e) = self.post("/v1/modules/self/health", &h).await
        {
            tracing::warn!(error = %e, "could not report health");
        }
        let (mut tx, mut rx) = ws.split();
        let mut ping = tokio::time::interval(Duration::from_secs(25));
        loop {
            tokio::select! {
                msg = rx.next() => {
                    let Some(msg) = msg else { return Ok(()) };
                    match msg.map_err(|e| SdkError::Ws(e.to_string()))? {
                        Message::Text(t) => {
                            match serde_json::from_str::<EventEnvelope>(t.as_str()) {
                                Ok(env) => handler(env).await,
                                Err(_) => tracing::trace!("non-event frame"),
                            }
                        }
                        Message::Close(_) => return Ok(()),
                        _ => {}
                    }
                }
                _ = ping.tick() => {
                    tx.send(Message::Ping(Vec::new().into()))
                        .await
                        .map_err(|e| SdkError::Ws(e.to_string()))?;
                }
            }
        }
    }
}
